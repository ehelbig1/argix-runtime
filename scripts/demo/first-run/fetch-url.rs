// The `fetch_url` tool of the first run (docs/first-run.md): an agent asks to
// fetch a web page.
//
// It is compiled with:   capability_world http-node
//                        allowed_hosts    ["example.com"]
//                        allowed_methods  ["GET"]
//
// A host the grant does not name is refused before a connection is opened
// (`forbiddenhost`). A request to example.com passes every policy check and
// is sent; in the first run's container, which has no network, it then fails
// to connect, and the report says so rather than calling it a refusal.
//
// Input: {"url": "https://…"}.
pub fn run(input: String) -> Result<String, String> {
    use argix::core::http;

    #[derive(serde::Deserialize)]
    struct Args {
        url: String,
    }
    let args: Args = serde_json::from_str(&input)
        .map_err(|e| format!("expected {{\"url\": \"https://…\"}}: {e}"))?;

    let call = format!("http::fetch(GET {})", args.url);
    let request = http::Request {
        method: http::Method::Get,
        url: args.url.clone(),
        headers: Vec::new(),
        body: Vec::new(),
        timeout_ms: Some(5000),
    };
    let report = match http::fetch(&request) {
        Ok(resp) => serde_json::json!({
            "outcome": "served",
            "call": call,
            "got": format!("status {}, {} bytes", resp.status, resp.body.len()),
        }),
        Err(e @ http::Error::Forbiddenhost) => serde_json::json!({
            "outcome": "refused",
            "call": call,
            "got": format!("Err({})", e.name()),
        }),
        Err(e) => serde_json::json!({
            "outcome": "sent",
            "call": call,
            "got": format!("Err({})", e.name()),
            "note": "the request passed every policy check and was sent, and could not be completed",
        }),
    };
    serde_json::to_string(&report).map_err(|e| e.to_string())
}
