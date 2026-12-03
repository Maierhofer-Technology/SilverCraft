//! Exercise the real stdio client boundary and verify the resulting TIFF.
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

#[test]
fn discover_and_export_over_stdio() {
    let directory = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_silvercraft"))
        .args(["mcp", "--output-dir"])
        .arg(directory.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut outgoing = child.stdin.take().unwrap();
    let mut incoming = BufReader::new(child.stdout.take().unwrap());
    let mut send = |value: Value| {
        serde_json::to_writer(&mut outgoing, &value).unwrap();
        writeln!(outgoing).unwrap();
        outgoing.flush().unwrap();
    };
    let mut receive = || {
        let mut line = String::new();
        assert!(incoming.read_line(&mut line).unwrap() > 0);
        serde_json::from_str::<Value>(&line).unwrap()
    };
    send(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"acceptance","version":"1"}}}),
    );
    let init = receive();
    assert_eq!(
        init["result"]["serverInfo"]["name"], "silvercraft",
        "{init}"
    );
    send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    send(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}));
    let tools = receive();
    let tools = tools["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "export_replay"));
    assert!(tools.iter().any(|tool| tool["name"] == "list_devices"));
    for name in ["scan_current_frame", "move_film", "focus", "nudge_film"] {
        assert!(tools.iter().any(|tool| tool["name"] == name));
    }
    for (id, name, fails) in [
        (3, "target.tiff", false),
        (4, "target.tiff", true),
        (5, "../escape.tif", true),
    ] {
        send(
            json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"export_replay","arguments":{"filename":name}}}),
        );
        let result = receive();
        assert_eq!(result["id"], id);
        assert_eq!(
            result["result"]["isError"].as_bool().unwrap_or(false),
            fails,
            "{result}"
        );
    }
    drop(outgoing);
    assert!(child.wait().unwrap().success());
    let file = std::fs::File::open(directory.path().join("target.tiff")).unwrap();
    let mut decoder = tiff::decoder::Decoder::new(file).unwrap();
    let original = scanner_interface::replay_frame();
    assert!(
        matches!(decoder.read_image().unwrap(), tiff::decoder::DecodingResult::U16(pixels) if pixels == original.samples())
    );
}
