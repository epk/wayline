use netlink_packet_core::{NLM_F_REQUEST, NetlinkBuffer, NlaBuffer, NlasIterator};
use std::net::Ipv4Addr;

#[cfg(target_os = "linux")]
use anyhow::{Context, Result, bail};
#[cfg(target_os = "linux")]
use socket2::{Domain, Protocol, Socket, Type};
#[cfg(target_os = "linux")]
use std::io::Read;
#[cfg(target_os = "linux")]
use std::sync::OnceLock;
#[cfg(target_os = "linux")]
use std::time::Duration;

const NLMSG_HEADER_LEN: usize = 16;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const RTM_NEWRULE: u16 = 32;
#[cfg(target_os = "linux")]
const RTM_GETRULE: u16 = 34;
#[cfg(target_os = "linux")]
const NLM_F_DUMP: u16 = 0x300;
const FIB_RULE_HDR_LEN: usize = 12;
const AF_INET: u8 = 2;
const AF_INET6: u16 = 10;
const FRA_IIFNAME: u16 = 3;
const FRA_PRIORITY: u16 = 6;
const FRA_TABLE: u16 = 15;

#[cfg(target_os = "linux")]
const GENL_ID_CTRL: u16 = 0x10;
#[cfg(target_os = "linux")]
const CTRL_CMD_GETFAMILY: u8 = 3;
#[cfg(target_os = "linux")]
const CTRL_ATTR_FAMILY_ID: u16 = 1;
#[cfg(target_os = "linux")]
const CTRL_ATTR_FAMILY_NAME: u16 = 2;
#[cfg(target_os = "linux")]
const GENL_HDR_LEN: usize = 4;
#[cfg(target_os = "linux")]
const WG_CMD_GET_DEVICE: u8 = 0;
#[cfg(target_os = "linux")]
const WGDEVICE_A_IFNAME: u16 = 2;
const WGDEVICE_A_PEERS: u16 = 8;
const WGPEER_A_ENDPOINT: u16 = 4;
#[cfg(target_os = "linux")]
const MAX_READS: usize = 128;

const fn align4(len: usize) -> usize {
    (len + 3) & !3
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExitRule {
    pub table: u32,
    pub iif: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerEndpoint {
    None,
    V4(Ipv4Addr),
    V6,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DumpStep<T> {
    Continue,
    Done,
    Found(T),
    Error,
}

#[cfg(target_os = "linux")]
fn open_netlink(protocol: i32) -> Result<Socket> {
    let socket = Socket::new(Domain::from(16), Type::RAW, Some(Protocol::from(protocol)))
        .context("Cannot open netlink socket.")?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    socket.set_recv_buffer_size(64 * 1024)?;
    Ok(socket)
}

#[cfg(target_os = "linux")]
fn write_nla(buf: &mut [u8], kind: u16, value: &[u8]) -> Result<usize> {
    let total = 4 + value.len();
    let aligned = align4(total);
    let slot = buf
        .get_mut(..aligned)
        .context("Netlink attribute buffer overflow.")?;
    slot.fill(0);
    let mut attr = NlaBuffer::new(slot);
    attr.set_length(u16::try_from(total)?);
    attr.set_kind(kind);
    attr.value_mut().copy_from_slice(value);
    Ok(aligned)
}

fn parse_fib_rule(payload: &[u8], target_priority: u32) -> Option<ExitRule> {
    let (head, attrs) = payload.split_at_checked(FIB_RULE_HDR_LEN)?;
    if head[0] != AF_INET {
        return None;
    }
    let mut table = u32::from(head[4]);
    let mut priority = None;
    let mut iif = String::new();
    for attr in NlasIterator::new(attrs) {
        let attr = attr.ok()?;
        match attr.kind() {
            FRA_PRIORITY if attr.value().len() == 4 => {
                priority = Some(u32::from_ne_bytes([
                    attr.value()[0],
                    attr.value()[1],
                    attr.value()[2],
                    attr.value()[3],
                ]));
            }
            FRA_TABLE if attr.value().len() == 4 => {
                table = u32::from_ne_bytes([
                    attr.value()[0],
                    attr.value()[1],
                    attr.value()[2],
                    attr.value()[3],
                ]);
            }
            FRA_IIFNAME => {
                let raw = attr
                    .value()
                    .strip_suffix(&[0])
                    .unwrap_or_else(|| attr.value());
                iif = String::from_utf8_lossy(raw).into_owned();
            }
            _ => {}
        }
    }
    (priority == Some(target_priority) && table > 0).then_some(ExitRule { table, iif })
}

fn decode_rule_dump(data: &[u8], target_priority: u32, sequence: u32) -> DumpStep<ExitRule> {
    let mut offset = 0;
    while offset + NLMSG_HEADER_LEN <= data.len() {
        let Ok(message) = NetlinkBuffer::new_checked(&data[offset..]) else {
            return DumpStep::Error;
        };
        let length = usize::try_from(message.length()).unwrap_or(0);
        if length < NLMSG_HEADER_LEN || offset + length > data.len() {
            return DumpStep::Error;
        }
        if message.sequence_number() == sequence {
            match message.message_type() {
                NLMSG_DONE => return DumpStep::Done,
                NLMSG_ERROR => return DumpStep::Error,
                RTM_NEWRULE => {
                    if let Some(found) = parse_fib_rule(message.payload(), target_priority) {
                        return DumpStep::Found(found);
                    }
                }
                _ => {}
            }
        }
        offset += align4(length);
    }
    DumpStep::Continue
}

#[cfg(target_os = "linux")]
pub fn exit_rule(priority: u32) -> Result<Option<ExitRule>> {
    let socket = open_netlink(0)?;
    let mut request = [0_u8; NLMSG_HEADER_LEN + FIB_RULE_HDR_LEN];
    let mut header = NetlinkBuffer::new(&mut request[..]);
    header.set_length(u32::try_from(NLMSG_HEADER_LEN + FIB_RULE_HDR_LEN)?);
    header.set_message_type(RTM_GETRULE);
    header.set_flags(NLM_F_REQUEST | NLM_F_DUMP);
    header.set_sequence_number(1);
    request[NLMSG_HEADER_LEN] = AF_INET;
    if socket.send(&request)? != request.len() {
        bail!("Incomplete netlink rule query.");
    }
    let mut buffer = [0_u8; 8192];
    for _ in 0..MAX_READS {
        let size = (&socket).read(&mut buffer)?;
        match decode_rule_dump(&buffer[..size], priority, 1) {
            DumpStep::Found(rule) => return Ok(Some(rule)),
            DumpStep::Done => return Ok(None),
            DumpStep::Error => bail!("Netlink rule dump failed."),
            DumpStep::Continue => {}
        }
    }
    Ok(None)
}

#[cfg(not(target_os = "linux"))]
pub fn exit_rule(_priority: u32) -> anyhow::Result<Option<ExitRule>> {
    anyhow::bail!("Netlink requires Linux.")
}

fn parse_wg_endpoint(payload: &[u8]) -> PeerEndpoint {
    for attr in NlasIterator::new(payload).flatten() {
        if attr.kind() != WGDEVICE_A_PEERS {
            continue;
        }
        for peer in NlasIterator::new(attr.value()).flatten() {
            for field in NlasIterator::new(peer.value()).flatten() {
                if field.kind() != WGPEER_A_ENDPOINT {
                    continue;
                }
                let raw = field.value();
                if raw.len() < 2 {
                    continue;
                }
                let family = u16::from_ne_bytes([raw[0], raw[1]]);
                if family == u16::from(AF_INET) && raw.len() >= 8 {
                    return PeerEndpoint::V4(Ipv4Addr::new(raw[4], raw[5], raw[6], raw[7]));
                }
                if family == AF_INET6 {
                    return PeerEndpoint::V6;
                }
            }
        }
    }
    PeerEndpoint::None
}

#[cfg(target_os = "linux")]
fn wg_family_id(socket: &Socket) -> Result<u16> {
    static FAMILY: OnceLock<u16> = OnceLock::new();
    if let Some(&id) = FAMILY.get() {
        return Ok(id);
    }
    let name = b"wireguard\0";
    let attr_len = align4(4 + name.len());
    let total = NLMSG_HEADER_LEN + GENL_HDR_LEN + attr_len;
    let mut request = vec![0_u8; total];
    let mut header = NetlinkBuffer::new(&mut request[..]);
    header.set_length(u32::try_from(total)?);
    header.set_message_type(GENL_ID_CTRL);
    header.set_flags(NLM_F_REQUEST);
    header.set_sequence_number(1);
    request[NLMSG_HEADER_LEN] = CTRL_CMD_GETFAMILY;
    request[NLMSG_HEADER_LEN + 1] = 1;
    write_nla(
        &mut request[NLMSG_HEADER_LEN + GENL_HDR_LEN..],
        CTRL_ATTR_FAMILY_NAME,
        name,
    )?;
    if socket.send(&request)? != request.len() {
        bail!("Incomplete genetlink family query.");
    }
    let mut buffer = [0_u8; 4096];
    let size = (&*socket).read(&mut buffer)?;
    let message = NetlinkBuffer::new_checked(&buffer[..size])
        .map_err(|_| anyhow::anyhow!("Invalid genetlink reply."))?;
    if message.message_type() == NLMSG_ERROR {
        bail!("WireGuard netlink family unavailable.");
    }
    let (_, attrs) = message
        .payload()
        .split_at_checked(GENL_HDR_LEN)
        .context("Short genetlink reply.")?;
    for attr in NlasIterator::new(attrs).flatten() {
        if attr.kind() == CTRL_ATTR_FAMILY_ID && attr.value().len() == 2 {
            let id = u16::from_ne_bytes([attr.value()[0], attr.value()[1]]);
            let _ = FAMILY.set(id);
            return Ok(id);
        }
    }
    bail!("WireGuard netlink family ID missing.")
}

#[cfg(target_os = "linux")]
pub fn wireguard_endpoint(device: &str) -> Result<PeerEndpoint> {
    let socket = open_netlink(16)?;
    let family = wg_family_id(&socket)?;
    let mut ifname = device.as_bytes().to_vec();
    ifname.push(0);
    let attr_len = align4(4 + ifname.len());
    let total = NLMSG_HEADER_LEN + GENL_HDR_LEN + attr_len;
    let mut request = vec![0_u8; total];
    let mut header = NetlinkBuffer::new(&mut request[..]);
    header.set_length(u32::try_from(total)?);
    header.set_message_type(family);
    header.set_flags(NLM_F_REQUEST | NLM_F_DUMP);
    header.set_sequence_number(2);
    request[NLMSG_HEADER_LEN] = WG_CMD_GET_DEVICE;
    request[NLMSG_HEADER_LEN + 1] = 1;
    write_nla(
        &mut request[NLMSG_HEADER_LEN + GENL_HDR_LEN..],
        WGDEVICE_A_IFNAME,
        &ifname,
    )?;
    if socket.send(&request)? != request.len() {
        bail!("Incomplete WireGuard netlink query.");
    }
    let mut buffer = [0_u8; 8192];
    let mut found = PeerEndpoint::None;
    for _ in 0..MAX_READS {
        let size = (&socket).read(&mut buffer)?;
        let mut offset = 0;
        while offset + NLMSG_HEADER_LEN <= size {
            let Ok(message) = NetlinkBuffer::new_checked(&buffer[offset..size]) else {
                bail!("Malformed WireGuard netlink reply.");
            };
            let length = usize::try_from(message.length()).unwrap_or(0);
            if length < NLMSG_HEADER_LEN || offset + length > size {
                bail!("Truncated WireGuard netlink reply.");
            }
            if message.sequence_number() == 2 {
                match message.message_type() {
                    NLMSG_DONE => return Ok(found),
                    NLMSG_ERROR => bail!("WireGuard netlink query failed."),
                    kind if kind == family => {
                        if let Some((_, attrs)) = message.payload().split_at_checked(GENL_HDR_LEN) {
                            let endpoint = parse_wg_endpoint(attrs);
                            if endpoint != PeerEndpoint::None {
                                found = endpoint;
                            }
                        }
                    }
                    _ => {}
                }
            }
            offset += align4(length);
        }
    }
    Ok(found)
}

#[cfg(not(target_os = "linux"))]
pub fn wireguard_endpoint(_device: &str) -> anyhow::Result<PeerEndpoint> {
    anyhow::bail!("Netlink requires Linux.")
}

#[cfg(test)]
mod tests {
    use super::{
        AF_INET, AF_INET6, DumpStep, ExitRule, FIB_RULE_HDR_LEN, FRA_IIFNAME, FRA_PRIORITY,
        FRA_TABLE, NLMSG_HEADER_LEN, PeerEndpoint, RTM_NEWRULE, WGDEVICE_A_PEERS,
        WGPEER_A_ENDPOINT, align4, decode_rule_dump, parse_wg_endpoint,
    };
    use netlink_packet_core::{NetlinkBuffer, NlaBuffer};
    use std::net::Ipv4Addr;

    fn pack_nla(kind: u16, value: &[u8]) -> Vec<u8> {
        let total = 4 + value.len();
        let mut buf = vec![0_u8; align4(total)];
        let mut nla = NlaBuffer::new(&mut buf);
        nla.set_length(u16::try_from(total).unwrap_or(0));
        nla.set_kind(kind);
        nla.value_mut().copy_from_slice(value);
        buf
    }

    #[test]
    fn decodes_fib_rule_at_priority_6100() {
        let mut payload = vec![0_u8; FIB_RULE_HDR_LEN];
        payload[0] = AF_INET;
        payload.extend(pack_nla(FRA_PRIORITY, &6100_u32.to_ne_bytes()));
        payload.extend(pack_nla(FRA_TABLE, &101_u32.to_ne_bytes()));
        payload.extend(pack_nla(FRA_IIFNAME, b"br-lan\0"));
        let total = NLMSG_HEADER_LEN + payload.len();
        let mut msg = vec![0_u8; total];
        let mut header = NetlinkBuffer::new(&mut msg);
        header.set_length(u32::try_from(total).unwrap_or(0));
        header.set_message_type(RTM_NEWRULE);
        header.set_sequence_number(1);
        msg[NLMSG_HEADER_LEN..].copy_from_slice(&payload);
        assert_eq!(
            decode_rule_dump(&msg, 6100, 1),
            DumpStep::Found(ExitRule {
                table: 101,
                iif: "br-lan".into(),
            })
        );
        assert_eq!(decode_rule_dump(&msg, 6000, 1), DumpStep::Continue);
    }

    #[test]
    fn decodes_wireguard_v4_and_v6_endpoints() {
        let mut sin = [0_u8; 16];
        sin[0..2].copy_from_slice(&u16::from(AF_INET).to_ne_bytes());
        sin[4..8].copy_from_slice(&[174, 95, 6, 211]);
        let peer = pack_nla(0, &pack_nla(WGPEER_A_ENDPOINT, &sin));
        let attrs = pack_nla(WGDEVICE_A_PEERS, &peer);
        assert_eq!(
            parse_wg_endpoint(&attrs),
            PeerEndpoint::V4(Ipv4Addr::new(174, 95, 6, 211))
        );

        let mut sin6 = [0_u8; 28];
        sin6[0..2].copy_from_slice(&AF_INET6.to_ne_bytes());
        let peer6 = pack_nla(0, &pack_nla(WGPEER_A_ENDPOINT, &sin6));
        let attrs6 = pack_nla(WGDEVICE_A_PEERS, &peer6);
        assert_eq!(parse_wg_endpoint(&attrs6), PeerEndpoint::V6);
    }
}
