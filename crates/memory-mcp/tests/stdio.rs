#![cfg(windows)]
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

#[test]
fn anonymous_session_and_scoped_references() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_memory-mcp"))
        .arg("--redact")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut request = |id: u32, method: &str, params: Value| -> Value {
        let mut msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        if id != 0 {
            msg["id"] = id.into()
        }
        writeln!(input, "{msg}").unwrap();
        input.flush().unwrap();
        if id == 0 {
            return Value::Null;
        }
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], id);
        assert!(response["error"].is_null());
        response["result"].clone()
    };
    request(
        1,
        "initialize",
        json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"smoke","version":"1"}}),
    );
    request(0, "notifications/initialized", json!({}));
    let list = request(2, "tools/list", json!({}));
    let tools = list["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 7);
    for t in tools {
        assert!(t["outputSchema"].is_object())
    }
    let overview = request(
        3,
        "tools/call",
        json!({"name":"mem_overview","arguments":{"pin":true}}),
    );
    let frame = &overview["structuredContent"];
    assert!(frame["process_count"].as_u64().unwrap() > 0);
    let id = &frame["snapshot_id"];
    let page = request(
        4,
        "tools/call",
        json!({"name":"mem_top","arguments":{"snapshot_id":id,"limit":1}}),
    );
    let first = &page["structuredContent"]["rows"][0];
    assert!(first.get("name").is_none());
    assert_eq!(
        first["private_ws_bytes"],
        frame["top"][0]["private_ws_bytes"]
    );
    assert_eq!(first["process_ref"], frame["top"][0]["process_ref"]);
    let forgotten = request(
        5,
        "tools/call",
        json!({"name":"mem_forget","arguments":{"snapshot_id":id}}),
    );
    assert_eq!(forgotten["structuredContent"]["released"], true);
    let stale = request(
        6,
        "tools/call",
        json!({"name":"mem_top","arguments":{"snapshot_id":id}}),
    );
    assert_eq!(stale["isError"], true);
    drop(input);
    assert!(child.wait().unwrap().success());
}
