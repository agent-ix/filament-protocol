// SPDX-License-Identifier: AGPL-3.0-or-later
//! A checked package whose protocol declares an `await` (TC-154): recipe R's
//! unit with an armed event, an `await ... within [0,29]` matching a `Seen`
//! event, and the clock the await selects. Written by FSL's writer and
//! admitted by Contract IR's reader.

use filament_contract_model::{CheckedNodeId, CheckedPackageReadLimits, ClockConfiguration};
use filament_exact::Cancel;
use filament_protocol::checked_package::{admit, HandoffFiles};
use filament_protocol::link::{link, LinkedProtocol};
use fsl_command::checked_handoff::Corpus;
use fsl_command::package_inputs::ClockSelection;

use super::handoff::{request, written_request};

const ANCHOR: &str =
    "        attempt Tried by Service on M::Workflow::apply contracts [BeforeApply,AfterApply]";

const AWAIT: &str = r#"        event Armed by Service as (armed: M::Notice) { true };
        await Wait after Main::Armed using t clock "wait" within [0,29]
            match event Seen by Service as (seen: M::Notice) { true };
            then sequence WaitThen { } timeout sequence WaitTimeout { }
"#;

/// The admitted package and its linked protocol.
pub struct Awaiting {
    clause: CheckedNodeId,
    linked: LinkedProtocol,
}

impl Awaiting {
    pub fn new() -> Self {
        let unit = super::handoff::unit_text("unit-event-position.native");
        assert!(unit.contains(ANCHOR), "the recipe's attempt line moved");
        let source = unit.replacen(ANCHOR, &format!("{AWAIT}{ANCHOR}"), 1);
        let holder = tempfile::tempdir().expect("temporary directory");
        let path = holder.path().join("unit.native");
        std::fs::write(&path, source).expect("source file");
        let mut asked = request("event_position", Corpus::None);
        asked.emit.source = path;
        asked.emit.temporal_selections.push(ClockSelection {
            clause: "await Flow::Wait".into(),
            clock: ClockConfiguration::EventPosition {
                sequence_authority: "events-authority".into(),
            },
        });
        let handoff = written_request(asked);
        let owner = super::limits::Owner::new(Cancel::new());
        let context = owner.context();
        let files = HandoffFiles {
            checked_package: &handoff.files["checked-package.json"],
            selection: &handoff.files["selection.json"],
            identities: &handoff.files["identities.json"],
            equality: &handoff.files["equality.json"],
        };
        let package = match admit(
            &files,
            &handoff.evidence,
            CheckedPackageReadLimits::bounded(),
            &context,
        ) {
            Ok(admitted) => admitted.package().clone(),
            Err(refusal) => panic!("the awaiting package is refused: {refusal}"),
        };
        let clause = package
            .graph()
            .nodes()
            .map(|node| node.resolved_node())
            .find(|node| &*node.semantic_form == "protocol_clause")
            .expect("a protocol clause")
            .node_id
            .clone();
        let linked = link(&package, &clause, &context)
            .expect("the protocol links");
        Self { clause, linked }
    }

    pub fn linked(&self) -> &LinkedProtocol {
        &self.linked
    }

    pub fn clause(&self) -> &CheckedNodeId {
        &self.clause
    }
}
