use std::process::ExitCode;
fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().collect();
    match (
        a.get(1).map(String::as_str),
        a.get(2).map(String::as_str),
        a.get(3),
    ) {
        (Some("validate"), Some("-c"), Some(p)) => match std::fs::read_to_string(p) {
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
                eprintln!("read {p}: {e}");
                ExitCode::from(1)
            }
        },
        _ => {
            eprintln!("usage: gateway validate -c <config.yaml>  (run: not implemented yet)");
            ExitCode::from(2)
        }
    }
}
