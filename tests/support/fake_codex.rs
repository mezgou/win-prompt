//! Standalone fabricated stdio peer. Built by the account process test with the pinned rustc.

use std::io::{self, Write};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

fn main() -> io::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("read") => serve()?,
        Some("login") => await_cancel()?,
        Some("exit") => {}
        Some("stall") => {
            println!("ready");
            thread::sleep(Duration::from_secs(15));
        }
        Some("descendant") => {
            let _holder = Command::new(std::env::current_exe()?)
                .creation_flags(0x0800_0000)
                .arg("stall")
                .stdout(Stdio::inherit())
                .spawn()?;
        }
        Some("oversized") => {
            for _ in 0..513 {
                io::stdout().write_all(&[b'x'; 8192])?;
            }
        }
        Some("flood") => {
            let mut out = io::stdout().lock();
            for _ in 0..100_000 {
                out.write_all(b"{}\n")?;
            }
        }
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    }
    Ok(())
}

fn serve() -> io::Result<()> {
    let home = std::env::var("CODEX_HOME").unwrap().replace('\\', "\\\\");
    for key in [
        "OPENAI_API_KEY",
        "CODEX_API_KEY",
        "RUST_LOG",
        "CODEX_AUTH_ISSUER",
    ] {
        assert!(std::env::var_os(key).is_none());
    }
    for _ in 0..128 {
        io::stderr().write_all(&[b'x'; 8192])?;
    }

    expect("initialize")?;
    println!(r#"{{"id":1,"result":{{"codexHome":"{home}"}}}}"#);
    expect("initialized")?;
    expect("account/gatewayOAuth/read")?;
    println!(r#"{{"id":2,"result":{{"providerId":"openai","required":false}}}}"#);
    expect("account/read")?;
    reply_account(3);
    expect("account/rateLimits/read")?;
    println!(r#"{{"method":"account/updated","params":{{"reason":"workspaceRoutingReady"}}}}"#);
    println!(r#"{{"id":4,"result":{{"rateLimits":{{"secondary":{{"usedPercent":62}}}}}}}}"#);
    expect("account/read")?;
    reply_account(5);
    Ok(())
}

fn expect(method: &str) -> io::Result<()> {
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    assert!(line.contains(&format!("\"method\":\"{method}\"")));
    Ok(())
}

fn reply_account(id: u32) {
    println!(
        r#"{{"id":{id},"result":{{"account":{{"type":"chatgpt"}},"requiresOpenaiAuth":true}}}}"#
    );
}

fn await_cancel() -> io::Result<()> {
    let home = std::env::var("CODEX_HOME").unwrap();
    let escaped = home.replace('\\', "\\\\");
    expect("initialize")?;
    println!(r#"{{"id":1,"result":{{"codexHome":"{escaped}"}}}}"#);
    expect("initialized")?;
    expect("account/gatewayOAuth/read")?;
    println!(r#"{{"id":2,"result":{{"providerId":"openai","required":false}}}}"#);
    expect("account/read")?;
    println!(r#"{{"id":3,"result":{{"requiresOpenaiAuth":true,"account":null}}}}"#);
    expect("account/login/start")?;
    let issuer = "https://auth.openai.com/oauth/authorize";
    let callback = "http://127.0.0.1:41234/auth/callback";
    let url = format!("{issuer}?redirect_uri={callback}");
    println!(r#"{{"id":4,"result":{{"type":"chatgpt","loginId":"pending","authUrl":"{url}"}}}}"#);

    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    assert!(line.contains("\"method\":\"account/login/cancel\""));
    assert!(line.contains("\"loginId\":\"pending\""));
    std::fs::write(std::path::Path::new(&home).join("cancelled"), b"ack")
}
