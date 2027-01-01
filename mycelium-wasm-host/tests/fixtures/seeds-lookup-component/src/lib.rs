//! `seeds/lookup`, the sample component of the first example (`docs/examples/first-fleet.md`): a seed's name in, where the
//! Riverside Seed Library keeps it out. A few lines of text in place of a real index, so the component is small enough to
//! read before you sign it.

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

struct Component;

impl Guest for Component {
    fn handle(req: Request) -> Response {
        let asked = String::from_utf8_lossy(&req.payload).trim().to_lowercase();
        let answer = match SHELVES.iter().find(|(seed, _)| *seed == asked) {
            Some((seed, place)) => format!("{seed}: {place}"),
            None => format!("no {asked} in this library"),
        };
        Response { payload: answer.into_bytes(), error: None }
    }
}

export!(Component);
