# Dependency and rights record

This record states what the build consumes and under which license. The
FSL crates and their companion crates are pinned by `rev` in `Cargo.toml`, as
the table states; the remaining first-party dependencies follow
`branch = "main"`. `Cargo.lock` holds the commit Cargo selected and is the one
place a revision is recorded.
`NFR-006-fix-the-consumed-dependency-set` states the obligation this record
discharges.

## Consumed crates

| Crate | Source | Declared license | Role |
| --- | --- | --- | --- |
| `fsl-command` | `agent-ix/filament-spec-language`, rev `2045504277de7fd9150031eb37c5ae641ef27043` (FSL v0.3.0) | `AGPL-3.0-or-later` | Publishes `checked_handoff::CheckedHandoffSelection` (FSL FR-517), compared with an admitted package, and the in-process handoff writer the tests call. |
| `fsl-package` | `agent-ix/filament-spec-language`, rev `2045504277de7fd9150031eb37c5ae641ef27043` (FSL v0.3.0) | `AGPL-3.0-or-later` | Publishes the bytes-only identity and equality file readers (FSL FR-531, FR-533), `protocol_view` and `causal_relation` (FSL FR-519), and `BarePackage` (FSL FR-531). |
| `fsl-eval` | `agent-ix/filament-spec-language`, rev `2045504277de7fd9150031eb37c5ae641ef27043` (FSL v0.3.0) | `AGPL-3.0-or-later` | Owns the slot evaluation `CheckedPackageEvaluation` (FSL FR-390, FR-520, FR-533) and the temporal `EvidencePackage` (FSL FR-532). |
| `fsl-semantics` | `agent-ix/filament-spec-language`, rev `2045504277de7fd9150031eb37c5ae641ef27043` (FSL v0.3.0) | `AGPL-3.0-or-later` | The channel overflow, loss selector and outstanding vocabulary the linked declarations retain (FR-051, FR-052); the wire graph that keys protocol nodes in tests. |
| `filament-checked`, `filament-eval`, `filament-exact`, `filament-semantic-value` | `agent-ix/filament-eval` rev `532da20abfdef4f4e0a2e498ba28d279de87bbb4`, `agent-ix/filament-exact` rev `d4d9096c732b1e6c374c502eb9f53f9a98b148f6`, `agent-ix/filament-semantic-value` rev `39fdb64c5bac78ab8833d646c97ebc1ba77cd1c3` | `AGPL-3.0-or-later` | The checked model (capability, temporal profile) the declarations link against, and the evaluation outcome, meter and value types that the slot and evidence calls take and return. |
| `fsl-foundation` | `agent-ix/filament-spec-language`, rev `2045504277de7fd9150031eb37c5ae641ef27043` (FSL v0.3.0) | `AGPL-3.0-or-later` | FSL's foundation crate. |
| `fsl-route`, `fsl-analyze`, `fsl-replay` | `agent-ix/filament-spec-language`, rev `2045504277de7fd9150031eb37c5ae641ef27043` (FSL v0.3.0) | `AGPL-3.0-or-later` | The capability-backend registry and candidate sets, the protocol analysis engine, `analyze_items` and `settle_run` (the finite-replay route), and the terminal-record, truth and settlement vocabulary the dispositions carry. Test-only companions `fsl-cst` and `fsl-forms` (same revision) build a realizability subject. |
| `filament-contract-model` | `agent-ix/filament-contract-ir`, direct pin `ac524cd0665b32931998fb0d90b4e16ac70b36c3` (unchanged from the base; matches FSL 2045504277's workspace pin) | `MIT OR Apache-2.0` | Owns `read_checked_package`, the admitted `CheckedPackageV2` and the refusal, incomplete-read and read-limit types. The one reader of the checked-package format. The lock also carries FSL's `branch = main` source at the same commit through `quoin-evidence` and `filament-analyze`; lock source identities remain distinct Cargo source identities. No Contract IR revision move occurred from base to this head. |
| `filament-observation` | `agent-ix/filament-observation`, rev `802cb0601eb36323111d00d49659f2c4a5529c99` | `AGPL-3.0-or-later` | Observation authority views used by the compensation kernel. |
| `filament-verification-contracts` | `agent-ix/filament-verification-contracts`, `main` | `AGPL-3.0-or-later` | E02 owner types. `build.rs` reads the commit Cargo selected from `Cargo.lock`. |
| `engineering-assurance` | `agent-ix/engineering-assurance`, `main`, `=0.7.1`, feature `claim-strength` only | `AGPL-3.0-or-later` | Owner of the claim-strength vocabulary (EA FR-022). This crate declares no strength enum of its own. |
| `sha2` | crates.io `=0.10.9` | `MIT OR Apache-2.0` | Carrier of the exact-byte SHA-256 of the FR-009 and FR-015 content digests. It supplies no schema, parser or authority. |
| `quoin-evidence` | `agent-ix/quoin`, `main` | `AGPL-3.0-or-later` | The scenario record and intake Quoin owns (FR-206). |
| `serde`, `serde_json`, `jsonschema` | crates.io | `MIT OR Apache-2.0` | Serialisation and closed-schema validation carriers. |
| `ix-trace-rs` | `agent-ix/ix-trace-rs`, `main` | `AGPL-3.0-or-later` | Trace attributes: `trace` binds tests to acceptance criteria and `implements` tags the code that implements one. |
| `tempfile` | crates.io | `MIT OR Apache-2.0` | Test-only temporary directories for the handoff the tests write. |

The permissive `MIT OR Apache-2.0` grants may be consumed under this
repository's `AGPL-3.0-or-later` decision.

This crate adds no copied parser, encoder, formal semantics or reader. The
recipe inputs under `tests/fixtures/checked-handoff/` are copies of FSL's
`examples/checked-handoff/` files, which FSL does not publish through its
crate; they are test inputs only.
