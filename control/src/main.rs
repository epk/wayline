#![forbid(unsafe_code)]

mod api;
mod auto;
mod changes;
mod clock;
mod columnar;
mod dimensions;
mod doctor;
mod egress;
mod encoding;
mod history;
mod identity;
mod journal;
mod native;
mod resolve;
mod router;
mod runtime;
mod service;
mod settings;
mod sqm;
mod telemetry;
mod ubus;
mod update;
mod wifi;

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::io::Read;
use std::path::Path;

fn parse<T: DeserializeOwned>(raw: &str) -> Result<T> {
    serde_json::from_str(raw).context("Invalid request.")
}

fn reply(value: impl Serialize) -> Result<Value> {
    Ok(serde_json::to_value(value)?)
}

fn applied(result: Result<()>) -> Result<Value> {
    result.map(|()| json!({"applied":true}))
}

fn privileged() -> Result<()> {
    ensure!(
        rustix::process::geteuid().is_root(),
        "Root access is required."
    );
    runtime::directory(Path::new(runtime::RUNTIME))
}

fn dispatch(method: &str, raw: &str) -> Result<Value> {
    ensure!(raw.len() <= 32_768, "Invalid request size.");
    match method {
        "get_state" => reply(api::state()?),
        "get_history" => encoding::reply(raw, &api::history(&parse(raw)?)?),
        "get_wifi_history" => encoding::reply(raw, &api::wifi_history(&parse(raw)?)?),
        "get_telemetry_history" => encoding::reply(raw, &api::telemetry_history(&parse(raw)?)?),
        "get_diagnostics" => reply(api::checkup()?),
        "purge_history" => api::purge_history(&parse(raw)?),
        "set_config" => api::set_config(parse(raw)?),
        "select_tunnel" => api::select(&parse(raw)?),
        "set_tunnel_enabled" => api::set_tunnel_enabled(&parse(raw)?),
        "check_update" | "install_update" => api::start_update(method),
        "clear_update" => api::clear_update(),
        "tick" => applied(service::tick()),
        "restart" => applied(service::restart()),
        "boot" | "start" | "reload" | "reconcile" => applied(service::reconcile()),
        "install" | "enable" => applied(service::lifecycle(service::Lifecycle::Enable)),
        "remove" | "disable" => applied(service::lifecycle(service::Lifecycle::Disable)),
        "stop" => applied(service::stop()),
        "running" | "status" => applied(service::running()),
        "enabled" => applied(service::enabled()),
        _ => anyhow::bail!("Unknown operation {method}. Run wayline-ctl help."),
    }
}

fn run() -> Result<Value> {
    privileged()?;
    let mut arguments = std::env::args().skip(1);
    let method = arguments.next().context("An operation is required.")?;
    let raw = arguments.next().unwrap_or_else(|| "{}".into());
    ensure!(arguments.next().is_none(), "Invalid request size.");
    dispatch(&method, &raw)
}

const RPCD_METHODS: [(&str, bool); 12] = [
    ("get_state", false),
    ("get_history", true),
    ("get_wifi_history", true),
    ("get_telemetry_history", true),
    ("get_diagnostics", false),
    ("purge_history", true),
    ("set_config", true),
    ("select_tunnel", true),
    ("set_tunnel_enabled", true),
    ("check_update", false),
    ("install_update", false),
    ("clear_update", false),
];

fn rpcd_list() -> Value {
    let mut map = serde_json::Map::new();
    for (name, has_payload) in RPCD_METHODS {
        map.insert(
            name.to_owned(),
            if has_payload {
                json!({"payload": "str"})
            } else {
                json!({})
            },
        );
    }
    Value::Object(map)
}

fn rpcd_unwrap_value(value: Value) -> String {
    if let Value::Object(mut map) = value {
        if let Some(Value::String(payload)) = map.get("payload") {
            return payload.clone();
        }
        map.remove("ubus_rpc_session");
        if let Ok(cleaned) = serde_json::to_string(&Value::Object(map)) {
            return cleaned;
        }
    }
    "{}".into()
}

fn rpcd_unwrap(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "{}".into();
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return rpcd_unwrap_value(value);
    }
    trimmed.to_owned()
}

fn serve_ubus() -> Result<()> {
    ubus::serve("wayline", &RPCD_METHODS, |method, params| {
        router::forget();
        let result = (|| -> Result<Value> {
            ensure!(
                RPCD_METHODS.iter().any(|(name, _)| *name == method),
                "Unknown RPC method {method}."
            );
            let payload = rpcd_unwrap_value(params);
            dispatch(method, &payload)
        })();
        match result {
            Ok(value) => json!({"ok":true,"result":value}),
            Err(error) => json!({"ok":false,"error":error.to_string()}),
        }
    })
}

fn rpcd(action: Option<&str>, method: Option<&str>) -> Option<Result<bool>> {
    match (action, method) {
        (Some("list"), None) => {
            println!("{}", rpcd_list());
            Some(Ok(true))
        }
        (Some("call"), Some(method)) => {
            let result = (|| -> Result<Value> {
                privileged()?;
                ensure!(
                    matches!(
                        method,
                        "get_state"
                            | "get_history"
                            | "get_wifi_history"
                            | "get_telemetry_history"
                            | "get_diagnostics"
                            | "purge_history"
                            | "set_config"
                            | "select_tunnel"
                            | "set_tunnel_enabled"
                            | "check_update"
                            | "install_update"
                            | "clear_update"
                    ),
                    "Unknown RPC method {method}."
                );
                let mut input = String::new();
                std::io::stdin()
                    .take(32_769)
                    .read_to_string(&mut input)
                    .context("Could not read RPC request.")?;
                let payload = rpcd_unwrap(&input);
                dispatch(method, &payload)
            })();
            let envelope = match result {
                Ok(value) => json!({"ok":true,"result":value}),
                Err(error) => json!({"ok":false,"error":error.to_string()}),
            };
            println!("{envelope}");
            Some(Ok(true))
        }
        _ => None,
    }
}

const HELP: &str = "Usage: wayline-ctl <command>

Commands for people:
  help             Show this help.
  doctor           Check the installation and print a report to share.
  update           Install the newest signed release, including alpha and beta releases.
  update --check   Report whether a newer signed release exists.
  update --clear   After an interrupted update, confirm the installed package
                   matches the package manager and allow updates again.
  egress           Show the public egress IP through each tunnel and the WAN uplink.

The admin page, the scheduler and the service manager use the remaining
operations, which print JSON: get_state, get_history, get_wifi_history,
get_telemetry_history, get_diagnostics, purge_history, set_config,
select_tunnel, set_tunnel_enabled, check_update, install_update, clear_update,
tick, boot, start, stop, restart, reload, running, enabled, install, remove.";

fn human(command: &str, option: Option<&str>) -> Option<Result<bool>> {
    match (command, option) {
        ("help" | "--help" | "-h", None) => {
            println!("{HELP}");
            Some(Ok(true))
        }
        ("doctor", None) => Some(Ok(doctor::run())),
        ("serve", None) => Some(privileged().and_then(|()| serve_ubus()).map(|()| true)),
        ("update-job", None) => Some(privileged().and_then(|()| update::job()).map(|()| true)),
        ("update", None | Some("--check")) => Some(
            privileged()
                .and_then(|()| {
                    let operation = if option.is_none() {
                        update::Operation::Install
                    } else {
                        update::Operation::Check
                    };
                    update::run_now(operation)
                })
                .map(|status| {
                    println!("{}", status.message());
                    true
                }),
        ),
        ("update", Some("--clear")) => {
            Some(privileged().and_then(|()| update::clear()).map(|status| {
                println!("{}", status.message());
                true
            }))
        }
        ("egress", None) => Some(privileged().and_then(|()| router::inventory()).map(
            |inventory| {
                println!("{}", egress::render(&egress::probe(&inventory)));
                true
            },
        )),
        _ => None,
    }
}

fn main() {
    let mut arguments = std::env::args();
    let invoked = arguments.next().unwrap_or_default();
    let is_rpcd = Path::new(&invoked)
        .file_name()
        .is_some_and(|name| name == "wayline");
    let command = arguments.next().unwrap_or_default();
    let option = arguments.next();
    let third = arguments.next();
    if is_rpcd
        && let Some(outcome) = rpcd(
            (!command.is_empty()).then_some(command.as_str()),
            option.as_deref(),
        )
    {
        match outcome {
            Ok(healthy) => std::process::exit(i32::from(!healthy)),
            Err(error) => {
                eprintln!("wayline-ctl: {error:#}");
                std::process::exit(1);
            }
        }
    }
    if command.is_empty() {
        eprintln!("{HELP}");
        std::process::exit(2);
    }
    if command == "rpcd"
        && let Some(outcome) = rpcd(option.as_deref(), third.as_deref())
    {
        match outcome {
            Ok(healthy) => std::process::exit(i32::from(!healthy)),
            Err(error) => {
                eprintln!("wayline-ctl: {error:#}");
                std::process::exit(1);
            }
        }
    }
    if third.is_none()
        && let Some(outcome) = human(&command, option.as_deref())
    {
        match outcome {
            Ok(healthy) => std::process::exit(i32::from(!healthy)),
            Err(error) => {
                eprintln!("wayline-ctl: {error:#}");
                std::process::exit(1);
            }
        }
    }
    let result = match run() {
        Ok(value) => json!({"ok":true,"result":value}),
        Err(error) => json!({"ok":false,"error":error.to_string()}),
    };
    println!("{result}");
    if result["ok"] != true {
        std::process::exit(1);
    }
}
