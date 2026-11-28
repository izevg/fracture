use std::env;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ipnet::IpNet;
use proxy_os::{
    apply_tunnel_routes, create_tunnel_route_adapter, default_tunnel_snapshot_path,
    restore_tunnel_snapshot_file, TunnelDnsBackend, TunnelRoutePlan,
};

fn main() -> ExitCode {
    match run(env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("tunnel_routes: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    let parsed = parse_args(&args)?;
    let adapter = create_tunnel_route_adapter(parsed.dns_backend);

    match parsed.command {
        Command::Apply => {
            let plan = parsed.plan.ok_or_else(|| {
                "apply requires --tun <name> and at least one --server <ip>".to_string()
            })?;
            let snapshot = apply_tunnel_routes(adapter.as_ref(), &plan, &parsed.snapshot_path)
                .map_err(|error| error.to_string())?;
            println!(
                "applied tun={} physical={} gw_v4={:?} snapshot={}",
                plan.tun_interface,
                snapshot.physical.interface,
                snapshot.physical.gateway_v4,
                parsed.snapshot_path.display()
            );
            Ok(())
        }
        Command::Restore => {
            restore_tunnel_snapshot_file(adapter.as_ref(), &parsed.snapshot_path)
                .map_err(|error| error.to_string())?;
            println!("restored from {}", parsed.snapshot_path.display());
            Ok(())
        }
    }
}

#[derive(Debug)]
enum Command {
    Apply,
    Restore,
}

#[derive(Debug)]
struct Parsed {
    command: Command,
    plan: Option<TunnelRoutePlan>,
    snapshot_path: PathBuf,
    dns_backend: TunnelDnsBackend,
}

fn parse_args(args: &[String]) -> Result<Parsed, String> {
    if args.is_empty() {
        return Err(usage().into());
    }

    let command = match args[0].as_str() {
        "apply" => Command::Apply,
        "restore" => Command::Restore,
        other => return Err(format!("unknown command {other}\n{}", usage())),
    };

    let mut tun_interface = None;
    let mut server_ips = Vec::new();
    let mut dns_servers = Vec::new();
    let mut ipv6 = false;
    let mut bypass_cidrs = Vec::new();
    let mut managed_services = Vec::new();
    let mut snapshot_path = default_snapshot_path();
    let mut dns_backend = TunnelDnsBackend::default();

    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--tun" => {
                tun_interface = Some(required_value(args, &mut index, "--tun")?);
            }
            "--server" => {
                server_ips.push(parse_ip(&required_value(args, &mut index, "--server")?)?);
            }
            "--dns" => {
                dns_servers.push(parse_ip(&required_value(args, &mut index, "--dns")?)?);
            }
            "--bypass" => {
                let raw = required_value(args, &mut index, "--bypass")?;
                bypass_cidrs.push(
                    raw.parse::<IpNet>()
                        .map_err(|error| format!("invalid --bypass {raw}: {error}"))?,
                );
            }
            "--service" => {
                managed_services.push(required_value(args, &mut index, "--service")?);
            }
            "--snapshot" => {
                snapshot_path = PathBuf::from(required_value(args, &mut index, "--snapshot")?);
            }
            "--dns-backend" => {
                dns_backend = required_value(args, &mut index, "--dns-backend")?.parse()?;
            }
            "--ipv6" => {
                ipv6 = true;
                index += 1;
            }
            other => return Err(format!("unknown argument {other}\n{}", usage())),
        }
    }

    if dns_servers.is_empty() {
        dns_servers.extend([
            "1.1.1.1".parse::<IpAddr>().expect("dns"),
            "8.8.8.8".parse::<IpAddr>().expect("dns"),
        ]);
    }
    if managed_services.is_empty() {
        managed_services.push("Wi-Fi".into());
    }

    let plan = match command {
        Command::Apply => {
            let tun_interface =
                tun_interface.ok_or_else(|| "apply requires --tun <interface>".to_string())?;
            if server_ips.is_empty() {
                return Err("apply requires at least one --server <ip>".into());
            }
            Some(TunnelRoutePlan {
                tun_interface,
                server_ips,
                dns_servers,
                ipv6,
                bypass_cidrs,
                managed_services,
            })
        }
        Command::Restore => None,
    };

    Ok(Parsed {
        command,
        plan,
        snapshot_path,
        dns_backend,
    })
}

fn required_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    let value = args
        .get(*index + 1)
        .cloned()
        .ok_or_else(|| format!("{flag} requires a value"))?;
    *index += 2;
    Ok(value)
}

fn parse_ip(raw: &str) -> Result<IpAddr, String> {
    raw.parse()
        .map_err(|error| format!("invalid IP {raw}: {error}"))
}

fn default_snapshot_path() -> PathBuf {
    env::var_os("FRACTURE_STATE_DIR")
        .map(|dir| Path::new(&dir).join("tunnel-snapshot.json"))
        .unwrap_or_else(default_tunnel_snapshot_path)
}

fn usage() -> &'static str {
    "usage:\n  \
     cargo run -p proxy-os --example tunnel_routes -- apply --tun utun10 --server 203.0.113.5\n  \
     cargo run -p proxy-os --example tunnel_routes -- restore\n  \
     options: --dns <ip> --bypass <cidr> --service <macos-service> --ipv6 --snapshot <path> --dns-backend resolv-conf|resolvectl|auto"
}
