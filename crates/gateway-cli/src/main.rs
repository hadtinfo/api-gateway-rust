use std::process::ExitCode;

const USAGE: &str =
    "usage:\n  gateway validate -c <config.yaml>\n  gateway run --config <config.yaml>";

fn flag(a: &[String]) -> Option<&String> {
    a.iter()
        .position(|x| x == "-c" || x == "--config")
        .and_then(|i| a.get(i + 1))
}

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().collect();
    let Some(path) = flag(&a[1..]) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match a.get(1).map(String::as_str) {
        Some("validate") => match std::fs::read_to_string(path) {
            Ok(s) => match gateway_config::parse(&s) {
                Ok(c) => {
                    println!(
                        "ok: {} routes, {} upstreams",
                        c.routes.len(),
                        c.upstreams.len()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("invalid config: {e}");
                    ExitCode::from(1)
                }
            },
            Err(e) => {
                eprintln!("read {path}: {e}");
                ExitCode::from(1)
            }
        },
        Some("run") => {
            env_logger::init();
            match gateway_core::build_server(path) {
                Ok(server) => server.run_forever(),
                Err(e) => {
                    eprintln!("cannot start: {e}");
                    ExitCode::from(1)
                }
            }
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
