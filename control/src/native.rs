use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use wayline_support::{FIRMWARE_CONTRACTS, netlink};

pub const MAX_TUNNELS: usize = 8;
pub const OPENWRT_EXIT_PRIORITY: u32 = 6100;
const OPENWRT_DNS_PRIORITY: u32 = 6105;
const OPENWRT_DNS_MARK: &str = "0x5300";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Glinet,
    OpenWrt,
}

#[derive(Deserialize)]
pub struct List {
    pub tunnels: Vec<Tunnel>,
    #[serde(default)]
    pub default_tunnels: Value,
}

#[derive(Deserialize)]
pub struct Tunnel {
    pub id: String,
    #[serde(rename = "tunnel_id")]
    pub number: u32,
    pub enabled: bool,
    #[serde(default)]
    pub via: Via,
}

#[derive(Default, Deserialize)]
pub struct Via {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    configs: Vec<Group>,
}

#[derive(Deserialize)]
struct Group {
    #[serde(default)]
    id_list: Vec<Value>,
}

#[derive(Deserialize)]
struct Reply<T> {
    result: T,
}

impl Tunnel {
    pub fn startable(&self) -> bool {
        self.via
            .configs
            .iter()
            .any(|group| !group.id_list.is_empty())
    }
}

impl List {
    pub fn read() -> Result<Self> {
        match platform() {
            Platform::Glinet => call("get_tunnel", &json!({})),
            Platform::OpenWrt => openwrt_list(),
        }
    }

    pub fn only_changed(&self, after: &Self, number: u32) -> bool {
        self.tunnels.len() == after.tunnels.len()
            && self
                .tunnels
                .iter()
                .zip(&after.tunnels)
                .all(|(before, after)| {
                    before.number == after.number
                        && (before.number == number
                            || (before.id == after.id && before.enabled == after.enabled))
                })
            && self.default_tunnels == after.default_tunnels
    }
}

const MINIMUM: [u32; 3] = [4, 9, 0];
const MINIMUM_OPENWRT: [u32; 3] = [24, 10, 0];
const VPN_MODULE: &str = "/usr/lib/oui-httpd/rpc/vpn-client";
const OPENWRT_RELEASE: &str = "/etc/openwrt_release";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Unsupported,
    Monitoring,
    Full,
}

#[derive(Clone, Serialize)]
pub struct Compat {
    pub level: Level,
    pub verified: bool,
    pub firmware: String,
    pub message: String,
    pub features: Vec<Feature>,
}

impl Compat {
    pub fn monitoring_only(&mut self) {
        self.level = Level::Monitoring;
        self.verified = false;
        self.features = features(self.level);
        self.message = format!(
            "Firmware {} replies in a format that Wayline does not know. Monitoring and history work. Exit selection and Start and Stop are off.",
            self.firmware
        );
    }
}

#[derive(Clone, Serialize)]
pub struct Feature {
    pub name: &'static str,
    pub available: bool,
}

pub fn features(level: Level) -> Vec<Feature> {
    [
        ("Latency monitoring and history", Level::Monitoring),
        ("Settings", Level::Monitoring),
        ("Exit selection", Level::Full),
        ("Start and Stop", Level::Full),
        ("Automatic exit switching", Level::Full),
        ("Signed updates", Level::Unsupported),
    ]
    .into_iter()
    .map(|(name, needs)| Feature {
        name,
        available: level >= needs,
    })
    .collect()
}

fn version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text
        .trim()
        .split(|byte: char| !byte.is_ascii_digit() && byte != '.')
        .next()?
        .split('.')
        .map(str::parse::<u32>);
    let major = parts.next()?.ok()?;
    let minor = parts.next()?.ok()?;
    let patch = parts.next().and_then(Result::ok).unwrap_or(0);
    Some([major, minor, patch])
}

fn decide(firmware: &str, digest: Option<&str>) -> (Level, bool, String) {
    let Some(number) = version(firmware) else {
        return (
            Level::Unsupported,
            false,
            "Cannot read the firmware version.".into(),
        );
    };
    if number < MINIMUM {
        return (
            Level::Unsupported,
            false,
            format!("Firmware {firmware} is older than 4.9.0. Wayline needs 4.9.0 or newer."),
        );
    }
    match digest {
        None => (
            Level::Unsupported,
            false,
            "The native VPN module is missing.".into(),
        ),
        Some(digest) if FIRMWARE_CONTRACTS.contains(&digest) => (Level::Full, true, String::new()),
        Some(_) => (
            Level::Full,
            false,
            format!(
                "Firmware {firmware} is newer than the firmware that Wayline was tested on. Wayline checks every native reply and stops a change if a reply is not what it expects."
            ),
        ),
    }
}

fn openwrt_release(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let value = line.trim().strip_prefix("DISTRIB_RELEASE=")?;
        let value = value.trim().trim_matches('\'').trim_matches('"').trim();
        (!value.is_empty()).then(|| value.to_owned())
    })
}

fn decide_openwrt(release: &str, has_tools: bool) -> (Level, bool, String) {
    if !has_tools {
        return (
            Level::Unsupported,
            false,
            "OpenWrt network tools (ip, uci) are missing.".into(),
        );
    }
    if release.eq_ignore_ascii_case("snapshot") {
        return (Level::Full, true, String::new());
    }
    let Some(number) = version(release) else {
        return (
            Level::Unsupported,
            false,
            "Cannot read the OpenWrt release version.".into(),
        );
    };
    if number < MINIMUM_OPENWRT {
        return (
            Level::Full,
            false,
            format!(
                "OpenWrt {release} is older than 24.10.0. Wayline was tested on OpenWrt 25.12+."
            ),
        );
    }
    (Level::Full, true, String::new())
}

fn assess() -> (Platform, Compat) {
    let glversion = fs::read_to_string("/etc/glversion").unwrap_or_default();
    let glversion = glversion.trim();
    if !glversion.is_empty() {
        let digest = wayline_support::read(Path::new(VPN_MODULE), 131_072)
            .ok()
            .map(|data| wayline_support::digest(&data));
        let (level, verified, message) = decide(glversion, digest.as_deref());
        return (
            Platform::Glinet,
            Compat {
                features: features(level),
                level,
                verified,
                firmware: glversion.into(),
                message,
            },
        );
    }
    if let Ok(release_file) = fs::read_to_string(OPENWRT_RELEASE)
        && let Some(release) = openwrt_release(&release_file)
    {
        let has_tools = Path::new("/sbin/ip").exists() && Path::new("/sbin/uci").exists();
        let (level, verified, message) = decide_openwrt(&release, has_tools);
        return (
            Platform::OpenWrt,
            Compat {
                features: features(level),
                level,
                verified,
                firmware: format!("OpenWrt {release}"),
                message,
            },
        );
    }
    let (level, verified, message) = decide("", None);
    (
        Platform::Glinet,
        Compat {
            features: features(level),
            level,
            verified,
            firmware: "unknown".into(),
            message,
        },
    )
}

fn assessed() -> &'static (Platform, Compat) {
    static ASSESSED: OnceLock<(Platform, Compat)> = OnceLock::new();
    ASSESSED.get_or_init(assess)
}

pub fn platform() -> Platform {
    assessed().0
}

pub fn compat() -> Compat {
    assessed().1.clone()
}

pub fn require(level: Level) -> Result<()> {
    let compat = &assessed().1;
    ensure!(compat.level >= level, "{}", compat.message);
    Ok(())
}

pub fn contract() -> bool {
    assessed().1.level == Level::Full
}

pub fn supported() -> bool {
    assessed().1.level >= Level::Monitoring
}

pub fn bus<T: DeserializeOwned>(object: &str, method: &str, params: &Value) -> Result<T> {
    if let Ok(reply) = crate::ubus::call(object, method, params, std::time::Duration::from_secs(3))
    {
        return Ok(reply);
    }
    let encoded = serde_json::to_string(params)?;
    let reply = wayline_support::text(
        "ubus",
        &["-t", "3", "call", object, method, &encoded],
        262_144,
        4,
    )?;
    let reply = if reply.trim().is_empty() {
        "null"
    } else {
        &reply
    };
    serde_json::from_str(reply)
        .with_context(|| format!("Unknown reply from ubus {object} {method}."))
}

pub fn refusal(reply: &Value) -> Option<String> {
    reply.get("err_code")?;
    Some(
        reply
            .get("err_msg")
            .and_then(Value::as_str)
            .filter(|message| !message.is_empty())
            .map_or_else(
                || "The native VPN manager refused the change.".into(),
                |message| format!("The native VPN manager refused the change: {message}"),
            ),
    )
}

pub fn call<T: DeserializeOwned>(method: &str, params: &Value) -> Result<T> {
    let params = json!({"module":"vpn-client","func":method,"params":params}).to_string();
    let (timeout, deadline) = if matches!(method, "set_tunnel" | "order_tunnel") {
        ("30", 35)
    } else {
        ("3", 4)
    };
    let reply: Reply<T> = serde_json::from_str(&wayline_support::text(
        "ubus",
        &["-t", timeout, "call", "gl-session", "call", &params],
        262_144,
        deadline,
    )?)
    .context("Unknown native RPC response.")?;
    Ok(reply.result)
}

fn parse_rule_table(output: &str, priority: u32, required: Option<&str>) -> (Option<u32>, String) {
    let prefix = format!("{priority}:");
    let Some(line) = output.lines().find(|line| {
        let trimmed = line.trim_start();
        trimmed.starts_with(&prefix) && required.is_none_or(|token| trimmed.contains(token))
    }) else {
        return (None, String::new());
    };
    let mut tokens = line.split_whitespace();
    let table = loop {
        match tokens.next() {
            Some("lookup") => break tokens.next().and_then(|value| value.parse::<u32>().ok()),
            Some(_) => {}
            None => break None,
        }
    };
    (table, line.trim().to_owned())
}

fn parse_exit_rule(output: &str) -> (Option<u32>, String) {
    parse_rule_table(output, OPENWRT_EXIT_PRIORITY, None)
}

thread_local! {
    static NETWORK_UCI: RefCell<Option<Map<String, Value>>> = const { RefCell::new(None) };
}

pub fn network_uci() -> Result<Map<String, Value>> {
    if let Some(cached) = NETWORK_UCI.with_borrow(Clone::clone) {
        return Ok(cached);
    }
    let mut response: Map<String, Value> = bus("uci", "get", &json!({"config":"network"}))?;
    let Some(Value::Object(values)) = response.remove("values") else {
        anyhow::bail!("Unknown UCI network schema.");
    };
    NETWORK_UCI.set(Some(values.clone()));
    Ok(values)
}

pub fn forget_network_uci() {
    NETWORK_UCI.take();
}

pub fn active_exit_rule() -> Result<String> {
    if let Ok(found) = netlink::exit_rule(OPENWRT_EXIT_PRIORITY) {
        return Ok(found.map_or_else(String::new, |rule| {
            format!("{OPENWRT_EXIT_PRIORITY}:{}:{}", rule.iif, rule.table)
        }));
    }
    let output = wayline_support::text("ip", &["rule", "show"], 32_768, 3)?;
    Ok(parse_exit_rule(&output).1)
}

pub fn openwrt_active_table() -> Result<Option<u32>> {
    if let Ok(found) = netlink::exit_rule(OPENWRT_EXIT_PRIORITY) {
        return Ok(found.map(|rule| rule.table));
    }
    let output = wayline_support::text("ip", &["rule", "show"], 32_768, 3)?;
    Ok(parse_exit_rule(&output).0)
}

pub fn openwrt_lan_device(network: &Map<String, Value>) -> String {
    network
        .get("lan")
        .and_then(|section| section.get("device").or_else(|| section.get("ifname")))
        .and_then(Value::as_str)
        .filter(|name| {
            !name.is_empty()
                && name.len() <= 15
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
        })
        .unwrap_or("br-lan")
        .to_owned()
}

pub fn openwrt_list() -> Result<List> {
    let network = network_uci()?;
    let active = openwrt_active_table()?;
    let mut tunnels = Vec::new();
    for (id, value) in &network {
        if value[".type"] != "interface" || value["proto"] != "wireguard" {
            continue;
        }
        let Some(table) = value["ip4table"]
            .as_str()
            .and_then(|raw| raw.parse::<u32>().ok())
            .filter(|table| *table > 0)
        else {
            continue;
        };
        let enabled = value["disabled"].as_str() != Some("1");
        let peer_type = format!("wireguard_{id}");
        let has_peer = network
            .values()
            .any(|section| section[".type"].as_str() == Some(peer_type.as_str()));
        let configs = if has_peer {
            vec![Group {
                id_list: vec![Value::String(id.clone())],
            }]
        } else {
            Vec::new()
        };
        tunnels.push(Tunnel {
            id: id.clone(),
            number: table,
            enabled,
            via: Via {
                kind: "wireguard".into(),
                configs,
            },
        });
    }
    tunnels.sort_by(|left, right| {
        (Some(left.number) != active, left.number, &left.id).cmp(&(
            Some(right.number) != active,
            right.number,
            &right.id,
        ))
    });
    Ok(List {
        tunnels,
        default_tunnels: json!(active),
    })
}

fn sync_dns_rule(target_table: u32, target: &str) -> bool {
    let Ok(output) = wayline_support::text("ip", &["rule", "show"], 32_768, 3) else {
        return false;
    };
    let marker = format!("fwmark {OPENWRT_DNS_MARK}");
    let Some(current) = parse_rule_table(&output, OPENWRT_DNS_PRIORITY, Some(&marker)).0 else {
        return false;
    };
    if current == target_table {
        return true;
    }
    let priority = OPENWRT_DNS_PRIORITY.to_string();
    let added = wayline_support::text(
        "ip",
        &[
            "rule",
            "add",
            "fwmark",
            OPENWRT_DNS_MARK,
            "lookup",
            target,
            "priority",
            &priority,
        ],
        8192,
        4,
    )
    .is_ok();
    if added {
        let old = current.to_string();
        let _ = wayline_support::text(
            "ip",
            &[
                "rule",
                "del",
                "fwmark",
                OPENWRT_DNS_MARK,
                "lookup",
                &old,
                "priority",
                &priority,
            ],
            8192,
            4,
        );
    }
    true
}

fn persist_rule_lookup(section: &str, target: &str) -> bool {
    let check = format!("network.{section}");
    if wayline_support::text("uci", &["-q", "get", &check], 256, 2).is_err() {
        return false;
    }
    let key = format!("network.{section}.lookup");
    if wayline_support::text("uci", &["-q", "get", &key], 256, 2)
        .is_ok_and(|value| value.trim() == target)
    {
        return false;
    }
    let setting = format!("{key}={target}");
    wayline_support::text("uci", &["set", &setting], 4096, 4).is_ok()
}

fn persist_openwrt_exit(target: &str, has_dns_rule: bool) {
    let mut dirty = persist_rule_lookup("lan_vpn", target);
    if has_dns_rule {
        dirty |= persist_rule_lookup("dnsproxy_vpn", target);
    }
    if dirty {
        let _ = wayline_support::text("uci", &["commit", "network"], 4096, 4);
        forget_network_uci();
    }
}

pub fn openwrt_select_exit(target_table: u32, lan_device: &str) -> Result<()> {
    let current = openwrt_active_table()?;
    let target = target_table.to_string();
    if current != Some(target_table) {
        let priority = OPENWRT_EXIT_PRIORITY.to_string();
        wayline_support::text(
            "ip",
            &[
                "rule", "add", "iif", lan_device, "lookup", &target, "priority", &priority,
            ],
            8192,
            4,
        )
        .context("Could not add the OpenWrt exit routing rule.")?;
        if let Some(previous) = current {
            let old = previous.to_string();
            let _ = wayline_support::text(
                "ip",
                &[
                    "rule", "del", "iif", lan_device, "lookup", &old, "priority", &priority,
                ],
                8192,
                4,
            );
        }
        ensure!(
            openwrt_active_table()? == Some(target_table),
            "Exit routing rule verification failed."
        );
    }
    let has_dns_rule = sync_dns_rule(target_table, &target);
    persist_openwrt_exit(&target, has_dns_rule);
    Ok(())
}

pub fn openwrt_set_tunnel_enabled(section_id: &str, enabled: bool) -> Result<()> {
    let setting = format!("network.{section_id}.disabled={}", u8::from(!enabled));
    wayline_support::text("uci", &["set", &setting], 4096, 4)
        .context("Could not update UCI network configuration.")?;
    wayline_support::text("uci", &["commit", "network"], 4096, 4)
        .context("Could not commit UCI network configuration.")?;
    bus::<Value>("network", "reload", &json!({}))?;
    let action = if enabled { "up" } else { "down" };
    let _ = bus::<Value>(
        &format!("network.interface.{section_id}"),
        action,
        &json!({}),
    );
    Ok(())
}

pub fn ensure_cake_qdisc(device: &str, ingress: &str) {
    if platform() != Platform::OpenWrt {
        return;
    }
    let has_egress = wayline_support::text("tc", &["qdisc", "show", "dev", device], 8192, 2)
        .is_ok_and(|existing| {
            existing.contains("qdisc cake")
                && existing.contains("overhead 80")
                && existing.contains("rtt 150")
        });
    if !has_egress {
        let _ = wayline_support::text(
            "tc",
            &[
                "qdisc",
                "replace",
                "dev",
                device,
                "root",
                "cake",
                "diffserv4",
                "nat",
                "wash",
                "ack-filter",
                "overhead",
                "80",
                "rtt",
                "150ms",
            ],
            4096,
            2,
        );
    }
    let has_ingress = wayline_support::text("tc", &["qdisc", "show", "dev", ingress], 8192, 2)
        .is_ok_and(|existing| {
            existing.contains("qdisc cake")
                && existing.contains("overhead 80")
                && existing.contains("rtt 150")
        });
    if !has_ingress {
        if wayline_support::text("ip", &["link", "show", ingress], 4096, 2).is_err()
            && wayline_support::text(
                "ip",
                &["link", "add", "name", ingress, "type", "ifb"],
                4096,
                2,
            )
            .is_err()
        {
            return;
        }
        let _ = wayline_support::text("ip", &["link", "set", ingress, "up"], 4096, 2);
        let _ = wayline_support::text(
            "tc",
            &[
                "qdisc",
                "replace",
                "dev",
                ingress,
                "root",
                "cake",
                "diffserv4",
                "ingress",
                "nat",
                "wash",
                "overhead",
                "80",
                "rtt",
                "150ms",
            ],
            4096,
            2,
        );
        let _ = wayline_support::text(
            "tc",
            &[
                "qdisc", "replace", "dev", device, "handle", "ffff:", "ingress",
            ],
            4096,
            2,
        );
        let _ = wayline_support::text(
            "tc",
            &[
                "filter", "replace", "dev", device, "parent", "ffff:", "protocol", "all", "prio",
                "10", "matchall", "action", "mirred", "egress", "redirect", "dev", ingress,
            ],
            4096,
            2,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{Level, decide, decide_openwrt, openwrt_release, parse_exit_rule, version};
    use wayline_support::FIRMWARE_CONTRACTS;

    #[test]
    fn refusals() {
        use super::refusal;
        use serde_json::json;
        assert_eq!(refusal(&json!({})), None);
        assert_eq!(refusal(&json!({"tunnel_id":8151})), None);
        assert_eq!(
            refusal(&json!({"err_code":20_001_213,"err_msg":"VPN configuration is busy"})),
            Some("The native VPN manager refused the change: VPN configuration is busy".into())
        );
        assert_eq!(
            refusal(&json!({"err_code":1})),
            Some("The native VPN manager refused the change.".into())
        );
    }

    #[test]
    fn versions() {
        assert_eq!(version("4.9.1"), Some([4, 9, 1]));
        assert_eq!(version("4.10.0\n"), Some([4, 10, 0]));
        assert_eq!(version("5.0-beta1"), Some([5, 0, 0]));
        assert_eq!(version("4.9.1_release2"), Some([4, 9, 1]));
        assert_eq!(version("garbage"), None);
        assert_eq!(version(""), None);
    }

    #[test]
    fn policy() {
        let known = Some(FIRMWARE_CONTRACTS[0]);
        for firmware in ["4.9.0", "4.9.1", "4.10.3", "5.0.0"] {
            let (level, verified, _) = decide(firmware, known);
            assert!(level == Level::Full && verified, "{firmware}");
        }
        for contract in FIRMWARE_CONTRACTS {
            let (level, verified, _) = decide("4.11.0", Some(contract));
            assert!(level == Level::Full && verified, "{contract}");
        }
        for firmware in ["4.9.2", "4.10.0", "5.1.0"] {
            let (level, verified, message) = decide(firmware, Some("changed"));
            assert!(level == Level::Full && !verified && !message.is_empty());
        }
        assert!(decide("4.8.9", known).0 == Level::Unsupported);
        assert!(decide("3.0.0", known).0 == Level::Unsupported);
        assert!(decide("", known).0 == Level::Unsupported);
        assert!(decide("4.9.1", None).0 == Level::Unsupported);
    }

    #[test]
    fn openwrt_detection_and_rules() {
        let release =
            "DISTRIB_ID='OpenWrt'\nDISTRIB_RELEASE='25.12.6'\nDISTRIB_ARCH='aarch64_cortex-a53'\n";
        assert_eq!(openwrt_release(release).as_deref(), Some("25.12.6"));
        assert_eq!(
            openwrt_release("DISTRIB_RELEASE=\"SNAPSHOT\"\n").as_deref(),
            Some("SNAPSHOT")
        );
        assert_eq!(openwrt_release("DISTRIB_ID='OpenWrt'\n"), None);

        assert!(matches!(
            decide_openwrt("25.12.6", true),
            (Level::Full, true, _)
        ));
        assert!(matches!(
            decide_openwrt("SNAPSHOT", true),
            (Level::Full, true, _)
        ));
        assert!(matches!(
            decide_openwrt("23.05.5", true),
            (Level::Full, false, _)
        ));
        assert!(matches!(
            decide_openwrt("25.12.6", false),
            (Level::Unsupported, false, _)
        ));

        let rules = "0:\tfrom all lookup local \n6000:\tfrom all to 172.23.23.0/24 iif br-lan lookup main \n6100:\tfrom all iif br-lan lookup 102 \n32766:\tfrom all lookup main \n";
        let (table, line) = parse_exit_rule(rules);
        assert_eq!(table, Some(102));
        assert!(line.starts_with("6100:"));
        assert_eq!(
            parse_exit_rule("0:\tfrom all lookup local\n"),
            (None, String::new())
        );

        let dns_rules =
            "6100:\tfrom all iif br-lan lookup 101 \n6105:\tfrom all fwmark 0x5300 lookup 101 \n";
        assert_eq!(
            super::parse_rule_table(dns_rules, 6105, Some("fwmark 0x5300")).0,
            Some(101)
        );
        assert_eq!(
            super::parse_rule_table(
                "6105:\tfrom all iif eth0 lookup 101 \n",
                6105,
                Some("fwmark 0x5300")
            )
            .0,
            None
        );
    }
}
