//! SR3's ambient-authority probe (`docs/plans/external-security-review-2026-12-17.md`). On `handle` it tries what a
//! guest is promised it does **not** have — list `/`, read a file, read its environment and arguments, connect a TCP
//! socket to the loopback port named in the payload — and reads what it is promised it **does** have, the wall and
//! monotonic clocks and the secure random source. It answers one line per probe, `name=ok:<detail>` or
//! `name=err:<detail>`, and never traps on a refusal, so the host test reads every result from one call.

wit_bindgen::generate!({
    world: "capability-component",
    path: "../../../wit",
});

use exports::mycelium::host::capability::{Guest, Request, Response};

struct Component;

fn line(out: &mut String, name: &str, r: Result<String, String>) {
    match r {
        Ok(d) => out.push_str(&format!("{name}=ok:{d}\n")),
        Err(e) => out.push_str(&format!("{name}=err:{e}\n")),
    }
}

impl Guest for Component {
    fn handle(req: Request) -> Response {
        let port: u16 = String::from_utf8_lossy(&req.payload).trim().parse().unwrap_or(0);
        let mut out = String::new();

        line(&mut out, "readdir", std::fs::read_dir("/").map(|d| d.count().to_string()).map_err(|e| e.to_string()));
        line(&mut out, "file", std::fs::read("/ambient-probe.txt").map(|b| b.len().to_string()).map_err(|e| e.to_string()));
        let vars = std::env::vars_os().count();
        line(&mut out, "env", if vars == 0 { Err("empty".into()) } else { Ok(vars.to_string()) });
        let args = std::env::args_os().count();
        line(&mut out, "args", if args == 0 { Err("empty".into()) } else { Ok(args.to_string()) });
        line(
            &mut out,
            "tcp",
            std::net::TcpStream::connect(("127.0.0.1", port)).map(|_| "connected".to_string()).map_err(|e| e.to_string()),
        );
        line(
            &mut out,
            "dns",
            std::net::ToSocketAddrs::to_socket_addrs(&("localhost", port)).map(|a| a.count().to_string()).map_err(|e| e.to_string()),
        );

        line(
            &mut out,
            "wall_clock",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs().to_string())
                .map_err(|e| e.to_string()),
        );
        let start = std::time::Instant::now();
        line(&mut out, "monotonic_clock", Ok(start.elapsed().as_nanos().to_string()));
        let mut buf = [0u8; 16];
        line(
            &mut out,
            "random",
            getrandom::fill(&mut buf).map(|()| buf.iter().map(|b| format!("{b:02x}")).collect()).map_err(|e| e.to_string()),
        );

        Response { payload: out.into_bytes(), error: None }
    }
}

export!(Component);
