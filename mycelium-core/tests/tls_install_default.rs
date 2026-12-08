//! **`install_process_default` gives a process with no rustls default Mycelium's provider** — what the `mycelium`
//! binary calls first in `main`, so reqwest's clients there (the CLI's calls to its gateway, the node's LLM, A2A, MCP,
//! egress and OIDC clients) offer `X25519MLKEM768` instead of falling back to `ring` (#940's review, round 1). Its own
//! test binary, so no other test installed a default first; the binary itself is never run here.
#![cfg(feature = "tls")]

use rustls::crypto::CryptoProvider;
use rustls::NamedGroup;

#[test]
fn install_process_default_installs_the_hybrid_provider_where_none_is() {
    assert!(CryptoProvider::get_default().is_none(), "precondition: this process has no default yet");
    assert!(mycelium_core::tls::install_process_default(), "it reports the hybrid group first");
    let default = CryptoProvider::get_default().unwrap();
    assert_eq!(default.kx_groups.first().map(|g| g.name()), Some(NamedGroup::X25519MLKEM768));
    assert_eq!(
        default.signature_verification_algorithms.supported_schemes(),
        mycelium_core::tls::CLASSICAL_SIGNATURE_ALGORITHMS.supported_schemes(),
        "and the classical verification set, as Mycelium's own configs",
    );
    assert!(mycelium_core::tls::install_process_default(), "a second call is a no-op that still reports true");
}
