//! Standalone fabricated stdio peer. Built by the account process test with the pinned rustc.

use std::io::{self, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

fn main() -> io::Result<()> {
    isolated_environment()?;
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("--version") => {
            assert!(args.next().is_none());
            println!("codex-cli 0.180.0");
        }
        Some("version-patch") => println!("codex-cli 0.180.1"),
        Some("version-next") => println!("codex-cli 0.181.0"),
        Some("version-old") => println!("codex-cli 0.179.9"),
        Some("version-error") => {
            println!("codex-cli 0.180.0");
            io::stdout().flush()?;
            std::process::exit(19);
        }
        Some("version-stall") => {
            println!("codex-cli 0.180.0");
            io::stdout().flush()?;
            thread::sleep(Duration::from_secs(10));
        }
        Some("app-server") => {
            assert!(args.eq(["--listen", "stdio://"]));
            exchange("normal")?;
        }
        Some(
            mode @ ("storm" | "cancel-storm" | "stale" | "ambiguous" | "changed" | "wrong-home"
            | "gateway" | "held" | "missing-account" | "missing-recheck"),
        ) => exchange(mode)?,
        Some("read") => serve()?,
        Some("login") => await_cancel(false)?,
        Some("login-storm") => await_cancel(true)?,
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
    assert!(!line.contains("SYNTHETIC-PRIVATE"));
    assert!(!line.contains("threadId"));
    assert!(!line.contains("jsonrpc"));
    if method == "account/read" {
        assert!(line.contains("\"refreshToken\":false"));
    }
    Ok(())
}

fn reply_account(id: u32) {
    println!(
        r#"{{"id":{id},"result":{{"account":{{"type":"chatgpt"}},"requiresOpenaiAuth":true}}}}"#
    );
}

fn await_cancel(storm: bool) -> io::Result<()> {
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

    // Continue accepting cancellation even while the parent is waiting for
    // a browser result and our output queue is full.
    let producer = storm.then(|| {
        thread::spawn(|| {
            let mut out = io::stdout().lock();
            for _ in 0..16_384 {
                if out
                    .write_all(b"{\"method\":\"synthetic/event\"}\n")
                    .is_err()
                {
                    break;
                }
            }
        })
    });

    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    assert!(line.contains("\"method\":\"account/login/cancel\""));
    assert!(line.contains("\"loginId\":\"pending\""));
    std::fs::write(std::path::Path::new(&home).join("cancelled"), b"ack")?;
    if let Some(producer) = producer {
        producer.join().unwrap();
    }
    Ok(())
}

fn isolated_environment() -> io::Result<()> {
    let path = |name| PathBuf::from(std::env::var_os(name).unwrap());
    let home = path("CODEX_HOME");
    let profile = home.parent().unwrap().join("profile");
    let local = profile.join(r"AppData\Local");
    assert!(home.ends_with("disposable home"));
    assert!(path("USERPROFILE") == profile);
    assert!(path("LOCALAPPDATA") == local);
    assert!(path("APPDATA") == profile.join(r"AppData\Roaming"));
    assert!(path("TEMP") == local.join("Temp") && path("TMP") == path("TEMP"));
    assert!(std::env::current_dir()? == path("PATH"));
    assert!(path("PATH").starts_with(path("SystemRoot")));
    assert!(path("windir") == path("SystemRoot"));

    let allowed = [
        "SYSTEMROOT",
        "WINDIR",
        "PATH",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "TEMP",
        "TMP",
        "CODEX_HOME",
    ];
    assert!(std::env::vars_os().all(|(key, _)| {
        key.to_str()
            .is_some_and(|key| allowed.iter().any(|k| key.eq_ignore_ascii_case(k)))
    }));
    assert!(!profile.join(".agents").exists() && !profile.join(".codex").exists());
    Ok(())
}

fn exchange(mode: &str) -> io::Result<()> {
    let home = std::env::var("CODEX_HOME").unwrap().replace('\\', "\\\\");
    expect("initialize")?;
    if mode == "wrong-home" {
        println!(r#"{{"id":1,"result":{{"codexHome":"{home}-other"}}}}"#);
        return expect_eof();
    }
    println!(r#"{{"id":1,"result":{{"codexHome":"{home}"}}}}"#);
    expect("initialized")?;
    expect("account/gatewayOAuth/read")?;
    if mode == "gateway" {
        println!(r#"{{"id":2,"result":{{"providerId":"custom","required":true}}}}"#);
        return expect_eof();
    }
    println!(r#"{{"id":2,"result":{{"providerId":"openai","required":false}}}}"#);
    expect("account/read")?;
    if mode == "missing-account" {
        return incomplete_account(3);
    }
    if mode == "held" {
        let home = PathBuf::from(std::env::var_os("CODEX_HOME").unwrap());
        let marker = home.parent().unwrap().join("read.pending");
        std::fs::write(&marker, b"synthetic")?;
        expect_eof()?;
        return std::fs::remove_file(marker);
    }
    owner(3, Some("alpha"));
    expect("account/rateLimits/read")?;

    if mode == "storm" || mode == "cancel-storm" {
        interleaved_messages(mode == "cancel-storm")?;
    }
    if matches!(mode, "stale" | "ambiguous") {
        let error = concat!(
            r#"{"id":4,"error":{"code":-32000,"message":"SYNTHETIC-PRIVATE","#,
            r#""data":{"retryAfterSeconds":180}}}"#,
        );
        println!("{error}");
    } else {
        let limits = r#"{"primary":{"usedPercent":26}}"#;
        println!(r#"{{"id":4,"result":{{"accountId":"alpha","rateLimits":{limits}}}}}"#);
    }

    expect("account/read")?;
    if mode == "missing-recheck" {
        return incomplete_account(5);
    }
    let final_workspace = match mode {
        "changed" => Some("beta"),
        "ambiguous" => None,
        _ => Some("alpha"),
    };
    owner(5, final_workspace);
    expect_eof()
}

fn incomplete_account(id: u32) -> io::Result<()> {
    println!(r#"{{"id":{id},"result":{{"requiresOpenaiAuth":true}}}}"#);
    expect_eof()
}

fn owner(id: u32, workspace: Option<&str>) {
    let routing = workspace.map_or_else(String::new, |value| {
        format!(r#","workspaceRouting":{{"chatgptAccountId":"{value}"}}"#)
    });
    let account = r#"{"type":"chatgpt","email":"SYNTHETIC-PRIVATE"}"#;
    let owner = r#""requiresOpenaiAuth":true,"userId":"one""#;
    println!(r#"{{"id":{id},"result":{{"account":{account},{owner}{routing}}}}}"#);
}

fn interleaved_messages(cancel: bool) -> io::Result<()> {
    eprintln!("SYNTHETIC-PRIVATE");
    let requests = [
        "item/commandExecution/requestApproval",
        "item/fileChange/requestApproval",
        "account/chatgptAuthTokens/refresh",
        "mcpServer/elicitation/request",
    ];
    for method in requests {
        let mut output = io::stdout().lock();
        let hint = concat!(
            r#"{"method":"account/rateLimits/updated","params":{"rateLimits":{"#,
            r#""note":"SYNTHETIC-PRIVATE"}}}"#,
            "\n",
        );
        for _ in 0..1024 {
            output.write_all(hint.as_bytes())?;
        }
        if cancel {
            return Ok(());
        }

        // Even when IDs collide, a peer request is never a reply to the pending read.
        writeln!(
            output,
            r#"{{"method":"{method}","id":4,"params":{{"token":"SYNTHETIC-PRIVATE"}}}}"#
        )?;
        output.flush()?;
        drop(output);

        let mut refusal = String::new();
        io::stdin().read_line(&mut refusal)?;
        assert!(refusal.contains("\"id\":4") && refusal.contains("\"code\":-32601"));
        assert!(!refusal.contains("SYNTHETIC-PRIVATE") && !refusal.contains("\"result\""));
    }
    Ok(())
}

fn expect_eof() -> io::Result<()> {
    let mut extra = String::new();
    assert_eq!(
        io::stdin().read_line(&mut extra)?,
        0,
        "unexpected hidden RPC"
    );
    Ok(())
}
