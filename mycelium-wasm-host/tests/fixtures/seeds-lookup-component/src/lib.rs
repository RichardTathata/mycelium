//! `tool/seeds-lookup`, the sample component of the first example (`docs/examples/first-fleet.md`): a seed's name in, where
//! the Riverside Seed Library keeps it out. A few lines of text in place of a real index, and no library to read JSON with,
//! so you can read all of it before you sign it.

wit_bindgen::generate!({
    world: "capability-component",
    path: "../../../wit",
});

use exports::mycelium::host::capability::{Guest, Request, Response};

const SHELVES: [(&str, &str); 4] = [
    ("bean", "shelf 2, sow from May"),
    ("leek", "shelf 1, sow from March"),
    ("sunflower", "shelf 4, sow from April"),
    ("tomato", "shelf 3, sow indoors from March"),
];

/// A tool says what it does and what it takes, so that an agent can choose it.
const ABOUT: &str = r#"{"description": "Where the seed library keeps a seed, and when to sow it",
"inputSchema": {"type": "object", "properties": {"seed": {"type": "string"}}, "required": ["seed"]}}"#;

struct Component;

impl Guest for Component {
    fn handle(req: Request) -> Response {
        if req.kind == "describe" {
            return Response { payload: ABOUT.into(), error: None };
        }
        let arguments = String::from_utf8_lossy(&req.payload);
        let Some(asked) = text_field(&arguments, "seed").map(|s| s.trim().to_lowercase()) else {
            return Response { payload: Vec::new(), error: Some("name a seed: {\"seed\": \"tomato\"}".into()) };
        };
        // The answer is a JSON string made of the words above only, so nothing in it needs escaping.
        let answer = match SHELVES.iter().find(|(seed, _)| *seed == asked) {
            Some((seed, place)) => format!("\"{seed}: {place}\""),
            None => "\"no such seed in this library\"".into(),
        };
        Response { payload: answer.into_bytes(), error: None }
    }
}

/// The text of the field `name` of a JSON object; `None` if it has no such field, or if the field is not a text.
fn text_field(object: &str, name: &str) -> Option<String> {
    let (mut chars, mut depth, mut field) = (object.chars(), 0, None);
    while let Some(c) = chars.next() {
        match c {
            '{' | '[' => depth += 1,
            '}' | ']' => depth -= 1,
            ',' if depth == 1 => field = None,
            '"' => {
                let text = rest_of_text(&mut chars)?;
                match &field {
                    _ if depth != 1 => {} // inside another field's value
                    None => field = Some(text),
                    Some(f) if f == name => return Some(text),
                    Some(_) => {}
                }
            }
            _ => {}
        }
    }
    None
}

/// A JSON text from behind its opening quote to its closing one.
fn rest_of_text(chars: &mut std::str::Chars) -> Option<String> {
    let mut text = String::new();
    loop {
        text.push(match chars.next()? {
            '"' => return Some(text),
            '\\' => match chars.next()? {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                'b' => '\u{8}',
                'f' => '\u{c}',
                'u' => {
                    let code = (0..4).try_fold(0, |n, _| Some(n * 16 + chars.next()?.to_digit(16)?))?;
                    char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER) // no seed's name needs a pair of them
                }
                itself => itself,
            },
            c => c,
        });
    }
}

export!(Component);
