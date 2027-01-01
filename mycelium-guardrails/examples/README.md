# Guardrails: examples

[Keep agents within their limits, and know which limits hold](../../docs/examples/guardrail-fleet.md) shows these examples
as a moving diagram, walks through the code, and says what they do not show.

| Example | What it shows | Command |
|---|---|---|
| [`guardrail_fleet`](guardrail_fleet.rs) | three limits of different strength, in one fleet | `cargo run -p mycelium-guardrails --features compliance --example guardrail_fleet` |
| [`guardrail_wedge`](guardrail_wedge.rs) | the strongest of the three, on its own | `cargo run -p mycelium-guardrails --features compliance --example guardrail_wedge` |
| [`guardrail_viz`](guardrail_viz.rs) | the same in a browser, at `http://127.0.0.1:8097/`, until you stop it | `cargo run -p mycelium-guardrails --example guardrail_viz --features compliance,gateway,metrics-export` |

[`ci_smoke.sh`](../ci_smoke.sh) runs the first two in CI on every change. The toolchain is in the
[shared setup](../../examples/README.md#shared-setup).
