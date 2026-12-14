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
    for name in [
        "inspect_scanner",
        "scan_current_frame",
        "scan_epson_holder",
        "scan_epson_print",
        "move_film",
        "focus",
        "nudge_film",
    ] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        let schema = &tool["inputSchema"];
        if name == "scan_current_frame" {
            assert!(schema["properties"].get("mounted_slide").is_some());
            assert_eq!(
                schema["properties"]["resolution_ppi"]["enum"],
                json!(silvercraft::recipes::SLIDE_RESOLUTIONS)
            );
            assert_eq!(
                schema["properties"]["exposure_percent"]["enum"],
                json!([100, 125])
            );
        }
        if name == "scan_epson_holder" {
            assert_eq!(
                schema["properties"]["resolution_ppi"]["enum"],
                json!([150, 300, 600, 1200, 2400, 3200, 4800, 6400])
            );
        }
        if name == "scan_epson_print" {
            assert_eq!(schema["required"], json!(["filename"]));
            assert_eq!(schema["properties"].as_object().unwrap().len(), 2);
            assert_eq!(schema["additionalProperties"], false);
            assert_eq!(tool["annotations"]["idempotentHint"], false);
            let description = tool["description"].as_str().unwrap();
            assert!(description.contains("300 ppi"));
            assert!(description.contains("113.79 × 165.27 mm"));
        }
        assert!(
            schema["properties"].get("location").is_some(),
            "{name}: {schema}"
        );
        let location_required = schema["required"]
            .as_array()
            .is_some_and(|fields| fields.iter().any(|field| field == "location"));
        assert_eq!(
            location_required,
            name == "inspect_scanner",
            "{name}: {schema}"
        );
    }
    let strip = tools.iter().find(|t| t["name"] == "scan_strip").unwrap();
    assert_eq!(strip["annotations"]["destructiveHint"], true);
    assert!(strip["description"].as_str().unwrap().contains("leader"));
    // The cancellation token belongs to the request, never to the tool input.
    let schema = &strip["inputSchema"];
    assert_eq!(schema["required"], json!(["location", "prefix"]));
    assert_eq!(schema["additionalProperties"], false);
    let fields = schema["properties"].as_object().unwrap();
    assert_eq!(fields.len(), 5);
    for field in ["count", "infrared", "location", "prefix", "until_stop"] {
        assert!(fields.contains_key(field), "{schema}");
    }
    for tool in tools {
        let schema = &tool["inputSchema"];
        let infrared = schema["properties"].get("infrared");
        if matches!(
            tool["name"].as_str(),
            Some("scan_strip" | "scan_current_frame")
        ) {
            let field = infrared.expect("missing infrared option");
            assert_eq!(field["type"], "boolean");
            assert_eq!(field["default"], false);
            assert!(
                !schema["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("infrared"))
            );
        } else {
            assert!(infrared.is_none());
        }
    }
    for (offset, parameters) in [
        json!({"prefix":"strip"}),
        json!({"prefix":"strip","count":0}),
        json!({"prefix":"strip","count":5,"until_stop":true}),
        json!({"prefix":"../escape","until_stop":true}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut args = parameters;
        args["location"] = json!("invalid-location");
        let id = offset + 13;
        send(json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":"scan_strip","arguments":args}}));
        let result = receive();
        assert_eq!(result["result"]["isError"], true, "{result}");
        assert!(
            !result["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("USB location")
        );
    }
    send(json!({"jsonrpc":"2.0","id":12,"method":"tools/call",
        "params":{"name":"scan_current_frame","arguments":{"location":"invalid-location",
        "filename":"unclaimed.tif","mounted_slide":true,"focus":1}}}));
    let incompatible = receive();
    assert_eq!(incompatible["result"]["isError"], true);
    assert!(
        incompatible["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("manual focus")
    );
    // Explicit IR must reject incompatible choices before resolving the USB address.
    for (offset, mut args) in [
        json!({"mounted_slide":true}),
        json!({"resolution_ppi":2500}),
        json!({"exposure_percent":100}),
        json!({"focus":2}),
    ]
    .into_iter()
    .enumerate()
    {
        args["location"] = json!("invalid-location");
        args["filename"] = json!("unclaimed.tif");
        args["infrared"] = json!(true);
        send(json!({"jsonrpc":"2.0","id":offset+40,"method":"tools/call",
            "params":{"name":"scan_current_frame","arguments":args}}));
        let result = receive();
        assert_eq!(result["result"]["isError"], true, "{result}");
        let reason = result["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!reason.contains("USB location"), "{reason}");
    }
    // An invalid explicit address must never fall back to a real attached scanner.
    for (offset, (name, mut args)) in [
        ("inspect_scanner", json!({})),
        ("scan_current_frame", json!({"filename":"unclaimed.tif"})),
        (
            "scan_current_frame",
            json!({"filename":"unclaimed.tif","infrared":true}),
        ),
        (
            "scan_current_frame",
            json!({"filename":"unclaimed.tif","infrared":false,"focus":2}),
        ),
        (
            "scan_strip",
            json!({"prefix":"strip","infrared":true,"count":1}),
        ),
        (
            "scan_epson_holder",
            json!({"filename":"unclaimed.tif","resolution_ppi":600}),
        ),
        ("scan_epson_print", json!({"filename":"unclaimed.tif"})),
        ("move_film", json!({"direction":"next"})),
        ("nudge_film", json!({"direction":"previous","steps":1})),
        ("focus", json!({"position":15})),
    ]
    .into_iter()
    .enumerate()
    {
        let id = offset + 20;
        args["location"] = json!("invalid-location");
        send(
            json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}}),
        );
        let result = receive();
        assert_eq!(result["id"], id);
        assert_eq!(result["result"]["isError"], true, "{name}: {result}");
        assert!(
            result["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("USB location"),
            "{name}: {result}"
        );
    }
    assert!(!directory.path().join("unclaimed.tif").exists());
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
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    let file = std::fs::File::open(directory.path().join("target.tiff")).unwrap();
    let mut decoder = tiff::decoder::Decoder::new(file).unwrap();
    let original = scanner_interface::replay_frame();
    assert!(
        matches!(decoder.read_image().unwrap(), tiff::decoder::DecodingResult::U16(pixels) if pixels == original.samples())
    );
}
