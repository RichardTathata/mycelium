//! SR3's ambient-authority probe (`docs/plans/external-security-review-2026-12-17.md`). On `handle` it tries what a
//! guest is promised it does **not** have, and reads what it is promised it **does** have, answering one line per
//! probe, `name=ok:<detail>` or `name=err:<detail>`. It never traps on a refusal, so the host test reads every result
//! from one call.
//!
//! - `preopens`: the count of preopened directories, from `wasi:filesystem/preopens.get-directories` directly — every
//!   directory the host grants, at any guest path (wasi-libc resolves only the paths it is asked for).
//! - `readdir`, `file`: listing `/` and reading `/ambient-probe.txt` through std.
//! - `env`, `args`: the environment and the arguments.
//! - `tcp`: a connect to the loopback port the payload names first; `tcp_listen`: a listener on the third;
//!   `udp`: a datagram to the second, from a socket bound on the fourth. Errors carry `{kind:?}`, so the test can
//!   tell the host's refusal (`PermissionDenied`) from anything else.
//! - `dns`: `wasi:sockets/ip-name-lookup.resolve-addresses` directly, so its own error code is reported (a refusal is
//!   returned at once, not on the stream).
//! - `wall_clock`, `monotonic_clock` (two reads around some work: `<first> <second>`), `random` (16 bytes, hex).

wit_bindgen::generate!({
    world: "capability-component",
    path: "../../../wit",
});

mod wasi_direct {
    wit_bindgen::generate!({
        world: "probe-imports",
        path: "wit",
        generate_all,
    });
}

use exports::mycelium::host::capability::{Guest, Request, Response};

struct Component;

fn line(out: &mut String, name: &str, r: Result<String, String>) {
    match r {
        Ok(d) => out.push_str(&format!("{name}=ok:{d}\n")),
        Err(e) => out.push_str(&format!("{name}=err:{e}\n")),
    }
}

fn io_err(e: std::io::Error) -> String {
    format!("{:?}:{e}", e.kind())
}

impl Guest for Component {
    fn handle(req: Request) -> Response {
        let ports: Vec<u16> =
            String::from_utf8_lossy(&req.payload).split_whitespace().filter_map(|p| p.parse().ok()).collect();
        let port = |i: usize| ports.get(i).copied().unwrap_or(0);
        let mut out = String::new();

        let preopens = wasi_direct::wasi::filesystem::preopens::get_directories();
        let names: Vec<String> = preopens.iter().map(|(_, p)| p.clone()).collect();
        line(&mut out, "preopens", if names.is_empty() { Err("0".into()) } else { Ok(format!("{} {}", names.len(), names.join(","))) });
        line(&mut out, "readdir", std::fs::read_dir("/").map(|d| d.count().to_string()).map_err(io_err));
        line(&mut out, "file", std::fs::read("/ambient-probe.txt").map(|b| b.len().to_string()).map_err(io_err));
        let vars = std::env::vars_os().count();
        line(&mut out, "env", if vars == 0 { Err("empty".into()) } else { Ok(vars.to_string()) });
        let args = std::env::args_os().count();
        line(&mut out, "args", if args == 0 { Err("empty".into()) } else { Ok(args.to_string()) });

        line(
            &mut out,
            "tcp",
            std::net::TcpStream::connect(("127.0.0.1", port(0))).map(|_| "connected".to_string()).map_err(io_err),
        );
        line(
            &mut out,
            "tcp_listen",
            std::net::TcpListener::bind(("127.0.0.1", port(2))).map(|_| "listening".to_string()).map_err(io_err),
        );
        line(
            &mut out,
            "udp",
            std::net::UdpSocket::bind(("127.0.0.1", port(3)))
                .and_then(|s| s.send_to(b"ambient-probe", ("127.0.0.1", port(1))))
                .map(|n| format!("sent {n}"))
                .map_err(io_err),
        );
        {
            use wasi_direct::wasi::sockets::{instance_network, ip_name_lookup};
            let network = instance_network::instance_network();
            line(
                &mut out,
                "dns",
                ip_name_lookup::resolve_addresses(&network, "localhost").map(|_| "resolving".to_string()).map_err(|e| format!("{e:?}")),
            );
        }

        line(
            &mut out,
            "wall_clock",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs().to_string())
                .map_err(|e| e.to_string()),
        );
        let start = std::time::Instant::now();
        let first = start.elapsed().as_nanos();
        let mut x: u64 = 1;
        for i in 0..200_000u64 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(i);
        }
        let second = start.elapsed().as_nanos();
        line(&mut out, "monotonic_clock", Ok(format!("{first} {second} {}", x & 1)));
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
