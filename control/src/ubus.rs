use anyhow::{Context, Result, bail, ensure};
use serde::de::DeserializeOwned;
use serde_json::{Map, Number, Value};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

const SOCKET_PATH: &str = "/var/run/ubus/ubus.sock";
const HEADER_LEN: usize = 8;
const MAX_PAYLOAD: usize = 1024 * 1024;
const BLOB_ATTR_EXTENDED: u32 = 0x8000_0000;
const BLOB_ATTR_ID_MASK: u32 = 0x7f00_0000;
const BLOB_ATTR_ID_SHIFT: u32 = 24;
const BLOB_ATTR_LEN_MASK: u32 = 0x00ff_ffff;

const UBUS_MSG_HELLO: u8 = 0;
const UBUS_MSG_STATUS: u8 = 1;
const UBUS_MSG_DATA: u8 = 2;
const UBUS_MSG_LOOKUP: u8 = 4;
const UBUS_MSG_INVOKE: u8 = 5;
const UBUS_MSG_ADD_OBJECT: u8 = 6;

const UBUS_ATTR_STATUS: u8 = 1;
const UBUS_ATTR_OBJPATH: u8 = 2;
const UBUS_ATTR_OBJID: u8 = 3;
const UBUS_ATTR_METHOD: u8 = 4;
const UBUS_ATTR_SIGNATURE: u8 = 6;
const UBUS_ATTR_DATA: u8 = 7;

const BLOBMSG_TYPE_UNSPEC: u8 = 0;
const BLOBMSG_TYPE_ARRAY: u8 = 1;
const BLOBMSG_TYPE_TABLE: u8 = 2;
const BLOBMSG_TYPE_STRING: u8 = 3;
const BLOBMSG_TYPE_INT64: u8 = 4;
const BLOBMSG_TYPE_INT32: u8 = 5;
const BLOBMSG_TYPE_INT16: u8 = 6;
const BLOBMSG_TYPE_INT8: u8 = 7;
const BLOBMSG_TYPE_DOUBLE: u8 = 8;

const fn align4(len: usize) -> usize {
    (len + 3) & !3
}

struct Frame {
    kind: u8,
    seq: u16,
    peer: u32,
    body: Vec<u8>,
}

fn push_blob_attr(out: &mut Vec<u8>, id: u8, extended: bool, payload: &[u8]) -> Result<()> {
    let total = 4_usize
        .checked_add(payload.len())
        .context("ubus attribute overflow.")?;
    ensure!(
        total <= BLOB_ATTR_LEN_MASK as usize,
        "ubus attribute too large."
    );
    let mut header = (u32::from(id) << BLOB_ATTR_ID_SHIFT) | u32::try_from(total)?;
    if extended {
        header |= BLOB_ATTR_EXTENDED;
    }
    out.extend_from_slice(&header.to_be_bytes());
    out.extend_from_slice(payload);
    let pad = align4(total) - total;
    out.resize(out.len() + pad, 0);
    Ok(())
}

fn push_blobmsg(out: &mut Vec<u8>, kind: u8, name: Option<&str>, data: &[u8]) -> Result<()> {
    let name_bytes = name.map_or(&[][..], str::as_bytes);
    let name_len = u16::try_from(name_bytes.len()).context("blobmsg key too long.")?;
    let hdr_len = align4(2 + name_bytes.len() + 1);
    let mut payload = Vec::with_capacity(hdr_len + data.len());
    payload.extend_from_slice(&name_len.to_be_bytes());
    payload.extend_from_slice(name_bytes);
    payload.push(0);
    payload.resize(hdr_len, 0);
    payload.extend_from_slice(data);
    push_blob_attr(out, kind, true, &payload)
}

fn encode_value(out: &mut Vec<u8>, name: Option<&str>, value: &Value) -> Result<()> {
    match value {
        Value::Null => push_blobmsg(out, BLOBMSG_TYPE_UNSPEC, name, &[]),
        Value::Bool(flag) => push_blobmsg(out, BLOBMSG_TYPE_INT8, name, &[u8::from(*flag)]),
        Value::Number(num) => {
            if let Some(int) = num.as_i64() {
                if let Ok(small) = i32::try_from(int) {
                    push_blobmsg(out, BLOBMSG_TYPE_INT32, name, &small.to_be_bytes())
                } else {
                    push_blobmsg(out, BLOBMSG_TYPE_INT64, name, &int.to_be_bytes())
                }
            } else if let Some(uint) = num.as_u64() {
                let bits = i64::try_from(uint).unwrap_or(i64::MAX);
                push_blobmsg(out, BLOBMSG_TYPE_INT64, name, &bits.to_be_bytes())
            } else if let Some(float) = num.as_f64() {
                push_blobmsg(
                    out,
                    BLOBMSG_TYPE_DOUBLE,
                    name,
                    &float.to_bits().to_be_bytes(),
                )
            } else {
                push_blobmsg(out, BLOBMSG_TYPE_UNSPEC, name, &[])
            }
        }
        Value::String(text) => {
            let mut bytes = Vec::with_capacity(text.len() + 1);
            bytes.extend_from_slice(text.as_bytes());
            bytes.push(0);
            push_blobmsg(out, BLOBMSG_TYPE_STRING, name, &bytes)
        }
        Value::Array(items) => {
            let mut nested = Vec::new();
            for item in items {
                encode_value(&mut nested, None, item)?;
            }
            push_blobmsg(out, BLOBMSG_TYPE_ARRAY, name, &nested)
        }
        Value::Object(map) => {
            let mut nested = Vec::new();
            for (key, item) in map {
                encode_value(&mut nested, Some(key), item)?;
            }
            push_blobmsg(out, BLOBMSG_TYPE_TABLE, name, &nested)
        }
    }
}

fn encode_table_body(value: &Value) -> Result<Vec<u8>> {
    let mut nested = Vec::new();
    if let Value::Object(map) = value {
        for (key, item) in map {
            encode_value(&mut nested, Some(key), item)?;
        }
    }
    Ok(nested)
}

fn iter_attrs(mut data: &[u8]) -> Vec<(u8, bool, &[u8])> {
    let mut out = Vec::new();
    while data.len() >= 4 {
        let header = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
        let extended = (header & BLOB_ATTR_EXTENDED) != 0;
        let id = u8::try_from((header & BLOB_ATTR_ID_MASK) >> BLOB_ATTR_ID_SHIFT).unwrap_or(0);
        let len = (header & BLOB_ATTR_LEN_MASK) as usize;
        if len < 4 || len > data.len() {
            break;
        }
        out.push((id, extended, &data[4..len]));
        let step = align4(len);
        if step >= data.len() {
            break;
        }
        data = &data[step..];
    }
    out
}

fn decode_blobmsg_item(kind: u8, payload: &[u8]) -> Option<(String, Value)> {
    if payload.len() < 2 {
        return None;
    }
    let name_len = usize::from(u16::from_be_bytes([payload[0], payload[1]]));
    let hdr_len = align4(2 + name_len + 1);
    if hdr_len > payload.len() {
        return None;
    }
    let name = std::str::from_utf8(&payload[2..2 + name_len])
        .ok()?
        .to_owned();
    let data = &payload[hdr_len..];
    let value = match kind {
        BLOBMSG_TYPE_INT8 if !data.is_empty() => Value::Bool(data[0] != 0),
        BLOBMSG_TYPE_INT16 if data.len() >= 2 => {
            Value::from(i16::from_be_bytes([data[0], data[1]]))
        }
        BLOBMSG_TYPE_INT32 if data.len() >= 4 => {
            Value::from(i32::from_be_bytes([data[0], data[1], data[2], data[3]]))
        }
        BLOBMSG_TYPE_INT64 if data.len() >= 8 => Value::from(i64::from_be_bytes([
            data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7],
        ])),
        BLOBMSG_TYPE_DOUBLE if data.len() >= 8 => {
            let bits = u64::from_be_bytes([
                data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7],
            ]);
            Number::from_f64(f64::from_bits(bits)).map_or(Value::Null, Value::Number)
        }
        BLOBMSG_TYPE_STRING => {
            let raw = data.strip_suffix(&[0]).unwrap_or(data);
            Value::String(String::from_utf8_lossy(raw).into_owned())
        }
        BLOBMSG_TYPE_ARRAY => {
            let mut items = Vec::new();
            for (child_kind, _, child_payload) in iter_attrs(data) {
                if let Some((_, child)) = decode_blobmsg_item(child_kind, child_payload) {
                    items.push(child);
                }
            }
            Value::Array(items)
        }
        BLOBMSG_TYPE_TABLE => Value::Object(decode_table(data)),
        _ => Value::Null,
    };
    Some((name, value))
}

fn decode_table(data: &[u8]) -> Map<String, Value> {
    let mut map = Map::new();
    for (kind, _, payload) in iter_attrs(data) {
        if let Some((key, value)) = decode_blobmsg_item(kind, payload) {
            map.insert(key, value);
        }
    }
    map
}

fn write_frame(stream: &mut UnixStream, kind: u8, seq: u16, peer: u32, attrs: &[u8]) -> Result<()> {
    let mut frame = Vec::with_capacity(HEADER_LEN + 4 + attrs.len());
    frame.push(0);
    frame.push(kind);
    frame.extend_from_slice(&seq.to_be_bytes());
    frame.extend_from_slice(&peer.to_be_bytes());
    push_blob_attr(&mut frame, 0, false, attrs)?;
    stream.write_all(&frame)?;
    Ok(())
}

fn read_frame(stream: &mut UnixStream) -> Result<Frame> {
    let mut header = [0_u8; HEADER_LEN + 4];
    stream.read_exact(&mut header)?;
    let kind = header[1];
    let seq = u16::from_be_bytes([header[2], header[3]]);
    let peer = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
    let outer = u32::from_be_bytes([header[8], header[9], header[10], header[11]]);
    let len = (outer & BLOB_ATTR_LEN_MASK) as usize;
    ensure!((4..=MAX_PAYLOAD).contains(&len), "Invalid ubus frame size.");
    let payload_len = len - 4;
    let mut body = vec![0_u8; payload_len];
    if payload_len > 0 {
        stream.read_exact(&mut body)?;
    }
    Ok(Frame {
        kind,
        seq,
        peer,
        body,
    })
}

fn u32_attr(attrs: &[(u8, bool, &[u8])], id: u8) -> Option<u32> {
    attrs
        .iter()
        .find(|(kind, _, data)| *kind == id && data.len() == 4)
        .map(|(_, _, data)| u32::from_be_bytes([data[0], data[1], data[2], data[3]]))
}

fn str_attr(attrs: &[(u8, bool, &[u8])], id: u8) -> Option<String> {
    attrs
        .iter()
        .find(|(kind, _, _)| *kind == id)
        .map(|(_, _, data)| {
            let raw = data.strip_suffix(&[0]).unwrap_or(data);
            String::from_utf8_lossy(raw).into_owned()
        })
}

pub fn call<T: DeserializeOwned>(
    object: &str,
    method: &str,
    params: &Value,
    timeout: Duration,
) -> Result<T> {
    let mut stream = UnixStream::connect(SOCKET_PATH).context("Cannot connect to ubus socket.")?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let hello = read_frame(&mut stream)?;
    ensure!(hello.kind == UBUS_MSG_HELLO, "Expected ubus hello.");

    let mut lookup = Vec::new();
    let mut path = object.as_bytes().to_vec();
    path.push(0);
    push_blob_attr(&mut lookup, UBUS_ATTR_OBJPATH, false, &path)?;
    write_frame(&mut stream, UBUS_MSG_LOOKUP, 1, 0, &lookup)?;

    let mut obj_id = None;
    loop {
        let frame = read_frame(&mut stream)?;
        if frame.seq != 1 {
            continue;
        }
        let attrs = iter_attrs(&frame.body);
        match frame.kind {
            UBUS_MSG_DATA => {
                if let Some(id) = u32_attr(&attrs, UBUS_ATTR_OBJID) {
                    obj_id = Some(id);
                }
            }
            UBUS_MSG_STATUS => {
                let status = u32_attr(&attrs, UBUS_ATTR_STATUS).unwrap_or(0);
                ensure!(status == 0, "ubus lookup failed with status {status}.");
                break;
            }
            _ => {}
        }
    }
    let obj_id = obj_id.with_context(|| format!("ubus object {object} not found."))?;

    let mut invoke = Vec::new();
    push_blob_attr(&mut invoke, UBUS_ATTR_OBJID, false, &obj_id.to_be_bytes())?;
    let mut method_bytes = method.as_bytes().to_vec();
    method_bytes.push(0);
    push_blob_attr(&mut invoke, UBUS_ATTR_METHOD, false, &method_bytes)?;
    let data = encode_table_body(params)?;
    push_blob_attr(&mut invoke, UBUS_ATTR_DATA, false, &data)?;
    write_frame(&mut stream, UBUS_MSG_INVOKE, 2, obj_id, &invoke)?;

    let mut reply: Option<Value> = None;
    loop {
        let frame = read_frame(&mut stream)?;
        if frame.seq != 2 {
            continue;
        }
        let attrs = iter_attrs(&frame.body);
        match frame.kind {
            UBUS_MSG_DATA => {
                if let Some((_, _, payload)) = attrs.iter().find(|(k, _, _)| *k == UBUS_ATTR_DATA) {
                    reply = Some(Value::Object(decode_table(payload)));
                }
            }
            UBUS_MSG_STATUS => {
                let status = u32_attr(&attrs, UBUS_ATTR_STATUS).unwrap_or(0);
                ensure!(status == 0, "ubus invoke failed with status {status}.");
                break;
            }
            _ => {}
        }
    }
    let value = reply.unwrap_or(Value::Null);
    serde_json::from_value(value)
        .with_context(|| format!("Unknown reply from ubus {object} {method}."))
}

pub fn serve<F>(object: &str, methods: &[(&str, bool)], mut handler: F) -> Result<()>
where
    F: FnMut(&str, Value) -> Value,
{
    let mut stream = UnixStream::connect(SOCKET_PATH).context("Cannot connect to ubus socket.")?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let hello = read_frame(&mut stream)?;
    ensure!(hello.kind == UBUS_MSG_HELLO, "Expected ubus hello.");

    let mut signature = Vec::new();
    for &(name, has_payload) in methods {
        let mut args = Vec::new();
        if has_payload {
            push_blobmsg(
                &mut args,
                BLOBMSG_TYPE_INT32,
                Some("payload"),
                &i32::from(BLOBMSG_TYPE_STRING).to_be_bytes(),
            )?;
        }
        push_blobmsg(&mut signature, BLOBMSG_TYPE_TABLE, Some(name), &args)?;
    }

    let mut register = Vec::new();
    let mut path = object.as_bytes().to_vec();
    path.push(0);
    push_blob_attr(&mut register, UBUS_ATTR_OBJPATH, false, &path)?;
    push_blob_attr(&mut register, UBUS_ATTR_SIGNATURE, false, &signature)?;
    write_frame(&mut stream, UBUS_MSG_ADD_OBJECT, 1, 0, &register)?;

    let mut obj_id = None;
    loop {
        let frame = read_frame(&mut stream)?;
        if frame.seq != 1 {
            continue;
        }
        let attrs = iter_attrs(&frame.body);
        match frame.kind {
            UBUS_MSG_DATA => {
                if let Some(id) = u32_attr(&attrs, UBUS_ATTR_OBJID) {
                    obj_id = Some(id);
                }
            }
            UBUS_MSG_STATUS => {
                let status = u32_attr(&attrs, UBUS_ATTR_STATUS).unwrap_or(0);
                ensure!(status == 0, "ubus register failed with status {status}.");
                break;
            }
            _ => {}
        }
    }
    let obj_id = obj_id.context("ubus register returned no object id.")?;

    loop {
        let frame = match read_frame(&mut stream) {
            Ok(frame) => frame,
            Err(error) => bail!("ubus server read failed: {error}"),
        };
        if frame.kind != UBUS_MSG_INVOKE {
            continue;
        }
        let attrs = iter_attrs(&frame.body);
        let method = str_attr(&attrs, UBUS_ATTR_METHOD).unwrap_or_default();
        let params = attrs
            .iter()
            .find(|(k, _, _)| *k == UBUS_ATTR_DATA)
            .map_or_else(
                || Value::Object(Map::new()),
                |(_, _, p)| Value::Object(decode_table(p)),
            );
        let response = handler(&method, params);
        let encoded = encode_table_body(&response)?;
        let mut data_attrs = Vec::new();
        push_blob_attr(
            &mut data_attrs,
            UBUS_ATTR_OBJID,
            false,
            &obj_id.to_be_bytes(),
        )?;
        push_blob_attr(&mut data_attrs, UBUS_ATTR_DATA, false, &encoded)?;
        write_frame(
            &mut stream,
            UBUS_MSG_DATA,
            frame.seq,
            frame.peer,
            &data_attrs,
        )?;
        let mut status_attrs = Vec::new();
        push_blob_attr(
            &mut status_attrs,
            UBUS_ATTR_OBJID,
            false,
            &obj_id.to_be_bytes(),
        )?;
        push_blob_attr(
            &mut status_attrs,
            UBUS_ATTR_STATUS,
            false,
            &0_u32.to_be_bytes(),
        )?;
        write_frame(
            &mut stream,
            UBUS_MSG_STATUS,
            frame.seq,
            frame.peer,
            &status_attrs,
        )?;
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_table, encode_table_body};
    use serde_json::{Value, json};

    #[test]
    fn blobmsg_table_round_trips_nested_json() -> anyhow::Result<()> {
        let original = json!({
            "ok": true,
            "count": 42,
            "big": 1_797_475_000_000_i64,
            "ratio": 12.5,
            "name": "wg_brume3",
            "empty": null,
            "items": [1, "two", false, {"nested": [3, 4]}]
        });
        let encoded = encode_table_body(&original)?;
        let decoded = Value::Object(decode_table(&encoded));
        assert_eq!(decoded, original);
        Ok(())
    }
}
