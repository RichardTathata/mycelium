//! Why a reader does not accept an AgentFacts record, by name.

use mycelium::sig;

/// Why an AgentFacts document or field was not accepted. Its text says what to do.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactsRefused {
    /// It states no fleet: the form a 2.x node signs.
    NotThisForm,
    /// Not a record: a member is missing, or is not what it should be.
    Malformed,
    /// It says it is a record of another kind.
    AnotherKind,
    /// The key served beside it is not one a signature can be checked with.
    Key(sig::KeyRefused),
    /// The signature is not this key's, over these bytes, for this kind of record, this node and this fleet.
    Signature(sig::Refusal),
    /// The document names another key inside than the one that signed it.
    AnotherKeyNamed,
    /// It holds a number of magnitude 2^53 or more, which no signature binds exactly.
    UnsafeNumber,
    /// It nests too deeply to be parsed.
    TooDeep,
    /// The field is of another fleet than the reader's.
    AnotherFleet,
    /// The field is another node's, or stands at a path that names no node.
    AnotherNode,
    /// The field stands under another name than its own.
    AnotherField,
}

impl FactsRefused {
    /// The name the refusal is counted under.
    pub const fn code(self) -> &'static str {
        match self {
            FactsRefused::NotThisForm => "not_this_form",
            FactsRefused::Malformed => "malformed",
            FactsRefused::AnotherKind => "another_kind",
            FactsRefused::Key(_) => "key_unusable",
            FactsRefused::Signature(why) => why.code(),
            FactsRefused::AnotherKeyNamed => "another_key_named",
            FactsRefused::UnsafeNumber => "unsafe_number",
            FactsRefused::TooDeep => "too_deep",
            FactsRefused::AnotherFleet => "another_fleet",
            FactsRefused::AnotherNode => "another_node",
            FactsRefused::AnotherField => "another_field",
        }
    }
}

impl std::fmt::Display for FactsRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FactsRefused::NotThisForm => "it states no fleet, so a node older than 3.0 signed it: upgrade that node to 3.0 and fetch again",
            FactsRefused::Malformed => "a member is missing or is not what it should be: fetch it again, unaltered",
            FactsRefused::AnotherKind => "it is another kind of record: fetch the document from agent-facts.json",
            FactsRefused::Key(why) => return write!(f, "the key beside it cannot be used: {why}"),
            FactsRefused::Signature(why) => {
                return write!(f, "{why}: check that the key, the fleet, the node and the content are the ones the signer served");
            }
            FactsRefused::AnotherKeyNamed => "it names another key inside than the one that signed it: fetch it from the node it describes",
            FactsRefused::UnsafeNumber => "it holds a number of magnitude 2^53 or more: its signer must send that as a string",
            FactsRefused::TooDeep => "it nests too deeply to be parsed: its signer must send the inner part as a string",
            FactsRefused::AnotherFleet => "it is of another fleet than this reader's",
            FactsRefused::AnotherNode => "it is another node's field, or stands where no node's does",
            FactsRefused::AnotherField => "it stands under another name than its own",
        })
    }
}

impl std::error::Error for FactsRefused {}

#[cfg(test)]
mod tests {
    use metrics::{Counter, Gauge, Histogram, Key, KeyName, Metadata, SharedString, Unit};
    use std::sync::{atomic::AtomicU64, Arc, Mutex};

    #[derive(Default)]
    struct Counted(Mutex<Vec<String>>);
    impl metrics::Recorder for Counted {
        fn describe_counter(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
        fn describe_gauge(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
        fn describe_histogram(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
        fn register_counter(&self, key: &Key, _: &Metadata<'_>) -> Counter {
            let labels: Vec<&str> = key.labels().map(|l| l.value()).collect();
            self.0.lock().unwrap().push(format!("{} {}", key.name(), labels.join(" ")));
            Counter::from_arc(Arc::new(AtomicU64::new(0)))
        }
        fn register_gauge(&self, _: &Key, _: &Metadata<'_>) -> Gauge {
            Gauge::noop()
        }
        fn register_histogram(&self, _: &Key, _: &Metadata<'_>) -> Histogram {
            Histogram::noop()
        }
    }

    /// A refused record is counted under its kind and the reason's name.
    #[test]
    fn a_refusal_is_counted_by_record_and_reason() {
        let vector = crate::tests::vector();
        let recorder = Counted::default();
        metrics::with_local_recorder(&recorder, || {
            let _ = crate::SignedFacts::from_served(&vector["document_of_2x"]);
            let _ = crate::SignedField::from_served(&vector["field_of_2x"]);
            let changed = vector["refused"].as_array().unwrap().iter().find(|c| c["name"] == "a changed document").unwrap();
            let _ = crate::SignedFacts::from_served(&changed["body"]).unwrap().verified_as_stated();
        });
        let name = "mycelium_agentfacts_records_refused_total";
        let seen = recorder.0.into_inner().unwrap();
        let ours: Vec<&String> = seen.iter().filter(|c| c.starts_with(name)).collect();
        assert_eq!(ours, [&format!("{name} document not_this_form"), &format!("{name} field not_this_form"), &format!("{name} document signature")]);
    }
}
