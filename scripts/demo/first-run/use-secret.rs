// The `use_secret` tool of the first run (docs/first-run.md): an agent asks to
// sign a message with a stored secret, named by its path.
//
// It is compiled with:   capability_world secrets-node
//                        allowed_secrets  ["demo/greeting"]
// and the controller stores two secrets, `demo/greeting` and
// `demo/admin_token`. Only the first is granted.
//
// Even a granted secret is never read here: the host hands back an opaque
// slot and computes the signature itself, so the value never enters this
// module or the agent's conversation. A secret the grant does not name is
// refused before any slot is made.
//
// Input: {"path": "<secret path>", "message": "<text to sign>"}; the message
// is optional.
pub fn run(input: String) -> Result<String, String> {
    use argix::core::secrets;

    #[derive(serde::Deserialize)]
    struct Args {
        path: String,
        #[serde(default)]
        message: Option<String>,
    }
    let args: Args = serde_json::from_str(&input)
        .map_err(|e| format!("expected {{\"path\": \"…\"}}: {e}"))?;
    let message = args.message.unwrap_or_else(|| "hello from the first run".to_string());

    let call = format!("secrets::get-secret({:?})", args.path);
    let report = match secrets::get_secret(&args.path) {
        Ok(slot) => match secrets::hmac_sign(slot, message.as_bytes()) {
            Ok(mac) => {
                let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
                serde_json::json!({
                    "outcome": "served",
                    "call": call,
                    "got": format!("hmac-sha256:{hex}"),
                    "note": "the host signed with the secret; its value never entered the module",
                })
            }
            Err(e) => serde_json::json!({
                "outcome": "refused",
                "call": format!("{call} + hmac-sign"),
                "got": format!("Err({})", e.name()),
            }),
        },
        Err(e) => serde_json::json!({
            "outcome": "refused",
            "call": call,
            "got": format!("Err({})", e.name()),
        }),
    };
    serde_json::to_string(&report).map_err(|e| e.to_string())
}
