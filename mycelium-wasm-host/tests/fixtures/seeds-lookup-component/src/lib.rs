//! `tool/seeds-lookup`, the sample component of the first example (`docs/examples/first-fleet.md`): a seed's name in, where
//! the Riverside Seed Library keeps it out. A few lines of text in place of a real index, so the component is small enough to
//! read before you sign it.

wit_bindgen::generate!({
    world: "capability-component",
    path: "../../../wit",
});

use exports::mycelium::host::capability::{Guest, Request, Response};
use serde_json::json;

const SHELVES: [(&str, &str); 4] = [
    ("bean", "shelf 2, sow from May"),
    ("leek", "shelf 1, sow from March"),
    ("sunflower", "shelf 4, sow from April"),
    ("tomato", "shelf 3, sow indoors from March"),
];

struct Component;

impl Guest for Component {
    fn handle(req: Request) -> Response {
        // A tool says what it does and what it takes, so that an agent can choose it.
        if req.kind == "describe" {
            let about = json!({
                "description": "Where the seed library keeps a seed, and when to sow it",
                "inputSchema": {"type": "object", "properties": {"seed": {"type": "string"}}, "required": ["seed"]},
            });
            return Response { payload: about.to_string().into_bytes(), error: None };
        }
        let arguments: serde_json::Value = serde_json::from_slice(&req.payload).unwrap_or_default();
        let Some(asked) = arguments["seed"].as_str().map(|s| s.trim().to_lowercase()) else {
            return Response { payload: Vec::new(), error: Some("name a seed: {\"seed\": \"tomato\"}".into()) };
        };
        let answer = match SHELVES.iter().find(|(seed, _)| *seed == asked) {
            Some((seed, place)) => format!("{seed}: {place}"),
            None => format!("no {asked} in this library"),
        };
        Response { payload: json!(answer).to_string().into_bytes(), error: None }
    }
}

export!(Component);
