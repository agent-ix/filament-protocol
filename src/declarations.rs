// SPDX-License-Identifier: AGPL-3.0-or-later
//! FR-050, FR-051, FR-052: the authored role, channel, join and loop
//! declarations of one linked `protocol_clause`.
//!
//! Every value is read from the checked node's own content, through FSL's
//! `delivery` and `queue_capacity` accessors wherever FSL publishes one. The
//! module keeps no table of its own, mints no identity (a role instance
//! identity exists only where an observation names it), supplies no default
//! for an absent bound, overflow policy or `outstanding` rule, and evaluates
//! nothing: a symbolic capacity stays its authored name, a `predicate` join
//! stays a reference to its function node, and a loop's invariant and variant
//! stay references to their checked nodes.

use filament_checked::model::protocol::CheckedOutstanding;
use filament_contract_model::{CheckedNodeId, CheckedPackageV2, CheckedTerm, LiteralKind};
use filament_exact::NodeKey;
use filament_semantic_value::protocol::{ChannelOverflow, LossSelector};
use fsl_eval::context::EvalContext;
use fsl_package::protocol_view::{
    ControlOperation, Delivery, ProtocolView, QueueCapacity, await_anchor, channel_endpoints,
    choice_visibility, control_operation, delivery, queue_capacity,
};
use fsl_package::wire_id::WireGraph;
use fsl_package::{
    ProtocolOccurrenceSchema, RoleReplication, protocol_occurrence_schemas_from_read,
};

use crate::link::{LinkRefusal, argument, node, reference};

/// One authored role. The replication is FSL's own `RoleReplication`, read
/// through its occurrence schema: a static role is [`RoleReplication::Static`]
/// and a replicated role is one declaration with its population, `max` and
/// lifetime, never expanded into instances. FSL's `max` is required, so no
/// default is ever substituted for an absent one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoleDeclaration {
    /// The checked `role` node.
    pub node: CheckedNodeId,
    /// FSL's structural key of the node.
    pub key: NodeKey,
}

/// A channel's authored ordering.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Ordering {
    /// `ordering fifo by (binder) { key }`: order is judged per key.
    Fifo {
        /// The message binder node.
        binder: CheckedNodeId,
        /// The key node.
        key: CheckedNodeId,
    },
    /// `ordering unordered`.
    Unordered,
}

/// A queue's authored capacity. A symbolic capacity is never resolved.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Capacity {
    /// A written integer capacity.
    Literal(u64),
    /// `symbolic(name)`, by its authored name.
    Symbolic(Box<str>),
}

/// One authored channel with its queue.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChannelDeclaration {
    /// The checked `channel` node.
    pub node: CheckedNodeId,
    /// The checked `queue` node of the channel.
    pub queue: CheckedNodeId,
    /// The `role` node that sends, as FSL's `channel_endpoints` reads it.
    pub sender: CheckedNodeId,
    /// The `role` node that receives, as FSL's `channel_endpoints` reads it.
    pub receiver: CheckedNodeId,
    /// The type node of the message the channel carries, as FSL's
    /// `channel_endpoints` reads it.
    pub message_type: CheckedNodeId,
    /// The delivery premise, as FSL's `delivery` accessor reads it.
    pub delivery: Delivery,
    /// The authored ordering.
    pub ordering: Ordering,
    /// The authored capacity, as FSL's `queue_capacity` accessor reads it.
    pub capacity: Capacity,
    /// The authored overflow policy; FSL's grammar requires one.
    pub overflow: ChannelOverflow,
}

/// One authored `choice`: who decides and what that role sees at the
/// decision, as FSL's `choice_visibility` reads it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChoiceDeclaration {
    /// The `choice` control node.
    pub control: CheckedNodeId,
    /// FSL's structural key of the control.
    pub key: NodeKey,
    /// The `protocol` or `role` node that owns the decision.
    pub owner: CheckedNodeId,
    /// The `expression` nodes whose values the owner sees, in the order the
    /// node carries them.
    pub visible: Vec<CheckedNodeId>,
}

/// A join's authored policy (FSpec FR-171).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum JoinPolicy {
    /// `join all`.
    All,
    /// `join any`.
    Any,
    /// `join quorum(n)`.
    Quorum(u64),
    /// `join predicate(f)`, by the function node; never evaluated here.
    Predicate(CheckedNodeId),
}

/// One authored `parallel` join, keyed to the control identity the checked
/// package assigns.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JoinDeclaration {
    /// The `parallel` control node.
    pub control: CheckedNodeId,
    /// FSL's structural key of the control.
    pub key: NodeKey,
    /// The authored policy.
    pub policy: JoinPolicy,
    /// The labels of the joined branches, ascending as the package lists them.
    pub joined: Vec<Box<str>>,
    /// The authored `outstanding` rule, or `None` when the join has none.
    pub outstanding: Option<CheckedOutstanding>,
}

impl JoinDeclaration {
    /// The completed-branch count the policy requires, when it is a count:
    /// every joined branch for `all`, one for `any`, `n` for `quorum(n)`, and
    /// `None` for `predicate`, which is not evaluated.
    #[must_use]
    pub fn threshold(&self) -> Option<u64> {
        match &self.policy {
            JoinPolicy::All => u64::try_from(self.joined.len()).ok(),
            JoinPolicy::Any => Some(1),
            JoinPolicy::Quorum(count) => Some(*count),
            JoinPolicy::Predicate(_) => None,
        }
    }
}

/// One authored `repeat`, keyed to its control identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoopDeclaration {
    /// The `repeat` control node.
    pub control: CheckedNodeId,
    /// FSL's structural key of the control.
    pub key: NodeKey,
    /// The authored iteration maximum, or `None` when the loop has none.
    pub maximum: Option<u64>,
    /// The authored invariant, by its checked node. Not interpreted here.
    pub invariant: Option<CheckedNodeId>,
    /// The authored variant, by its checked node. Not interpreted here.
    pub variant: Option<CheckedNodeId>,
}

/// One authored `await`: the closed window `within [lower, upper]` that FSL
/// publishes on the checked node, in the units of the named clock and counted
/// from the anchor instant of the awaited `after` event. Never interpreted
/// here beyond its bounds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AwaitDeclaration {
    /// The `await` control node.
    pub control: CheckedNodeId,
    /// FSL's structural key of the control.
    pub key: NodeKey,
    /// The authored lower bound of the window.
    pub lower: u64,
    /// The authored upper bound of the window, inclusive.
    pub upper: u64,
    /// The authored clock name.
    pub clock: Box<str>,
    /// The `event` control or `compensation` template the await follows
    /// (the target of FSL's published `after = {kind, target}`), read from
    /// FSL's checked await accessor.
    pub anchor: CheckedNodeId,
}

/// Every role, channel, join and loop declaration of one linked protocol, in
/// the protocol view's order.
#[derive(Debug, Eq, PartialEq)]
pub struct Declarations {
    roles: Vec<RoleDeclaration>,
    channels: Vec<ChannelDeclaration>,
    joins: Vec<JoinDeclaration>,
    loops: Vec<LoopDeclaration>,
    choices: Vec<ChoiceDeclaration>,
    awaits: Vec<AwaitDeclaration>,
    requirements: Vec<CheckedNodeId>,
    schema: ProtocolOccurrenceSchema,
    clause: CheckedNodeId,
}

impl Declarations {
    /// FSL's occurrence schema of the clause: its roles, controls and repeat
    /// dimensions, which key every join and loop occurrence.
    #[must_use]
    pub fn schema(&self) -> &ProtocolOccurrenceSchema {
        &self.schema
    }

    /// FSL's replication declaration for `role`, borrowed from the one
    /// schema this package linked.
    #[must_use]
    pub fn role_replication(&self, role: &CheckedNodeId) -> Option<&RoleReplication> {
        let declaration = self.roles.iter().find(|declared| &declared.node == role)?;
        self.schema
            .roles
            .iter()
            .find(|slot| slot.key == declaration.key)
            .map(|slot| &slot.replication)
    }

    /// The authored maximum of a replicated role; `None` for a static role.
    #[must_use]
    pub fn role_max(&self, role: &CheckedNodeId) -> Option<u64> {
        match self.role_replication(role)? {
            RoleReplication::Static => None,
            RoleReplication::Replicated { max, .. } => Some(max.to_u64().unwrap_or(u64::MAX)),
        }
    }

    /// The role declarations.
    #[must_use]
    pub fn roles(&self) -> &[RoleDeclaration] {
        &self.roles
    }

    /// The channel declarations.
    #[must_use]
    pub fn channels(&self) -> &[ChannelDeclaration] {
        &self.channels
    }

    /// The join declarations.
    #[must_use]
    pub fn joins(&self) -> &[JoinDeclaration] {
        &self.joins
    }

    /// The loop declarations.
    #[must_use]
    pub fn loops(&self) -> &[LoopDeclaration] {
        &self.loops
    }

    /// The `choice` declarations.
    #[must_use]
    pub fn choices(&self) -> &[ChoiceDeclaration] {
        &self.choices
    }

    /// The choice declaration at control `id`.
    #[must_use]
    pub fn choice(&self, id: &CheckedNodeId) -> Option<&ChoiceDeclaration> {
        self.choices
            .iter()
            .find(|declaration| &declaration.control == id)
    }

    /// The `await` declarations.
    #[must_use]
    pub fn awaits(&self) -> &[AwaitDeclaration] {
        &self.awaits
    }

    /// The `await` declaration at control `id`.
    #[must_use]
    pub fn await_at(&self, id: &CheckedNodeId) -> Option<&AwaitDeclaration> {
        self.awaits
            .iter()
            .find(|declaration| &declaration.control == id)
    }

    /// The name of the checked package these declarations were read from.
    #[must_use]
    pub fn package(&self) -> &str {
        &self.clause.package
    }

    /// Whether `id` is the protocol clause or a node it declares: a role,
    /// channel, queue, join, loop or `await` control, or a temporal clause the
    /// protocol requires (FSL's `ProtocolView::requirements`). A reference to any
    /// other node is not a reference into this checked package's protocol.
    #[must_use]
    pub fn declares(&self, id: &CheckedNodeId) -> bool {
        &self.clause == id
            || self.role(id).is_some()
            || self
                .channels
                .iter()
                .any(|channel| &channel.node == id || &channel.queue == id)
            || self.join(id).is_some()
            || self.loop_at(id).is_some()
            || self.await_at(id).is_some()
            || self.requirements.contains(id)
    }

    /// The role declaration at `id`.
    #[must_use]
    pub fn role(&self, id: &CheckedNodeId) -> Option<&RoleDeclaration> {
        self.roles.iter().find(|role| &role.node == id)
    }

    /// The channel declaration at `id`.
    #[must_use]
    pub fn channel(&self, id: &CheckedNodeId) -> Option<&ChannelDeclaration> {
        self.channels.iter().find(|channel| &channel.node == id)
    }

    /// The join declaration at control `id`.
    #[must_use]
    pub fn join(&self, id: &CheckedNodeId) -> Option<&JoinDeclaration> {
        self.joins.iter().find(|join| &join.control == id)
    }

    /// The loop declaration at control `id`.
    #[must_use]
    pub fn loop_at(&self, id: &CheckedNodeId) -> Option<&LoopDeclaration> {
        self.loops
            .iter()
            .find(|declaration| &declaration.control == id)
    }

    /// Read every declaration of `view` from `package`.
    pub(crate) fn read(
        package: &CheckedPackageV2,
        view: &ProtocolView<'_>,
        context: &EvalContext<'_>,
    ) -> Result<Self, LinkRefusal> {
        let clause = view.clause();
        let unkeyed = |node: &CheckedNodeId| LinkRefusal::UnkeyedNode { node: node.clone() };
        let graph = WireGraph::new(
            package.resolved_graph().nodes.iter().map(|n| &n.node_id),
            context.bounds(),
            context.builder(),
        )
        .map_err(|error| match error {
            fsl_package::wire_id::WireIdError::Stopped(stop) => LinkRefusal::Stopped(stop),
            _ => unkeyed(clause),
        })?;
        let key_of = |id: &CheckedNodeId| {
            graph
                .key(id, context.bounds(), context.builder())
                .map_err(|error| match error {
                    fsl_package::wire_id::WireIdError::Stopped(stop) => LinkRefusal::Stopped(stop),
                    _ => unkeyed(id),
                })
        };
        let clause_key = key_of(clause)?;
        let schema =
            protocol_occurrence_schemas_from_read(package, context.bounds(), context.builder())
                .map_err(|refusal| match refusal {
                    fsl_package::OccurrenceRefusal::Stopped(stop) => LinkRefusal::Stopped(stop),
                    refusal => LinkRefusal::Occurrence(refusal),
                })?
                .into_iter()
                .map(|occurrence| occurrence.schema)
                .find(|schema| schema.workflow == clause_key)
                .ok_or_else(|| LinkRefusal::MissingMember {
                    node: clause.clone(),
                    member: "occurrence schema",
                })?;
        let mut declarations = Self {
            roles: Vec::new(),
            channels: Vec::new(),
            joins: Vec::new(),
            loops: Vec::new(),
            choices: Vec::new(),
            awaits: Vec::new(),
            requirements: view.requirements().iter().copied().cloned().collect(),
            schema,
            clause: clause.clone(),
        };
        let schema = &declarations.schema;
        for id in view.roles().iter().copied() {
            let key = key_of(id)?;
            let slot = schema
                .roles
                .iter()
                .find(|slot| slot.key == key)
                .ok_or_else(|| LinkRefusal::MissingMember {
                    node: id.clone(),
                    member: "role slot",
                })?;
            declarations.roles.push(RoleDeclaration {
                node: id.clone(),
                key,
            });
        }
        for id in view.channels().iter().copied() {
            declarations.channels.push(channel(package, view, id)?);
        }
        for id in view.controls().iter().copied() {
            let control = node(package, id)
                .ok_or_else(|| LinkRefusal::UnreadableNode { node: id.clone() })?;
            match control_operation(control) {
                Ok(ControlOperation::Parallel) => {
                    declarations.joins.push(join(package, id, key_of(id)?)?);
                }
                Ok(ControlOperation::Repeat) => {
                    declarations.loops.push(repeat(package, id, key_of(id)?)?);
                }
                Ok(ControlOperation::Choice) => {
                    let evidence = choice_visibility(control).map_err(LinkRefusal::View)?;
                    declarations.choices.push(ChoiceDeclaration {
                        control: id.clone(),
                        key: key_of(id)?,
                        owner: evidence.owner.clone(),
                        visible: evidence.visible.into_iter().cloned().collect(),
                    });
                }
                Ok(ControlOperation::Await) => {
                    declarations
                        .awaits
                        .push(await_control(package, id, key_of(id)?)?);
                }
                Ok(_) | Err(_) => {}
            }
        }
        Ok(declarations)
    }
}

fn member_of_node<'p>(
    package: &'p CheckedPackageV2,
    id: &CheckedNodeId,
    member: &'static str,
) -> Result<&'p CheckedTerm, LinkRefusal> {
    argument(package, id, member).ok_or_else(|| LinkRefusal::MissingMember {
        node: id.clone(),
        member,
    })
}

fn members(term: &CheckedTerm) -> Option<&[CheckedTerm]> {
    match term {
        CheckedTerm::Aggregate { members, .. } => Some(members),
        _ => None,
    }
}

fn named<'t>(members: &'t [CheckedTerm], wanted: &str) -> Option<&'t CheckedTerm> {
    members.iter().find_map(|term| match term {
        CheckedTerm::Binding { name, value, .. } if &**name == wanted => Some(value.as_ref()),
        _ => None,
    })
}

fn text(term: &CheckedTerm) -> Option<&str> {
    match term {
        CheckedTerm::Literal {
            value_kind: LiteralKind::Text,
            value,
            ..
        } => value.as_str(),
        _ => None,
    }
}

fn integer(term: &CheckedTerm) -> Option<u64> {
    match term {
        CheckedTerm::Literal {
            value_kind: LiteralKind::Integer,
            value,
            ..
        } => value
            .as_str()
            .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|digits| digits.parse().ok()),
        _ => None,
    }
}

fn malformed(node: &CheckedNodeId, member: &'static str) -> LinkRefusal {
    LinkRefusal::MalformedMember {
        node: node.clone(),
        member,
    }
}

fn ordering(channel: &CheckedNodeId, group: &CheckedTerm) -> Result<Ordering, LinkRefusal> {
    let bad = || malformed(channel, "ordering");
    let group = members(group).ok_or_else(bad)?;
    match named(group, "kind").and_then(text) {
        Some("unordered") => Ok(Ordering::Unordered),
        Some("fifo") => Ok(Ordering::Fifo {
            binder: named(group, "binder")
                .and_then(reference)
                .ok_or_else(bad)?
                .clone(),
            key: named(group, "key")
                .and_then(reference)
                .ok_or_else(bad)?
                .clone(),
        }),
        _ => Err(bad()),
    }
}

fn channel(
    package: &CheckedPackageV2,
    view: &ProtocolView<'_>,
    id: &CheckedNodeId,
) -> Result<ChannelDeclaration, LinkRefusal> {
    let channel_node =
        node(package, id).ok_or_else(|| LinkRefusal::UnreadableNode { node: id.clone() })?;
    let ends = channel_endpoints(channel_node).map_err(LinkRefusal::View)?;
    let ordering = ordering(id, member_of_node(package, id, "ordering")?)?;
    let delivery = delivery(channel_node).map_err(LinkRefusal::View)?;
    let queue = view
        .queues()
        .iter()
        .copied()
        .find(|queue| argument(package, queue, "channel").and_then(reference) == Some(id))
        .ok_or_else(|| LinkRefusal::MissingMember {
            node: id.clone(),
            member: "queue",
        })?;
    let queue_node = node(package, queue).ok_or_else(|| LinkRefusal::UnreadableNode {
        node: queue.clone(),
    })?;
    let capacity = match queue_capacity(queue_node).map_err(LinkRefusal::View)? {
        QueueCapacity::Literal(value) => Capacity::Literal(value),
        QueueCapacity::Symbolic(name) => Capacity::Symbolic(name.into()),
    };
    Ok(ChannelDeclaration {
        node: id.clone(),
        queue: queue.clone(),
        sender: ends.sender.clone(),
        receiver: ends.receiver.clone(),
        message_type: ends.message_type.clone(),
        delivery,
        ordering,
        capacity,
        overflow: overflow(package, queue)?,
    })
}

/// The overflow policy a queue authors; FSL's grammar requires one.
fn overflow(
    package: &CheckedPackageV2,
    queue: &CheckedNodeId,
) -> Result<ChannelOverflow, LinkRefusal> {
    let bad = || malformed(queue, "overflow");
    let policy = member_of_node(package, queue, "overflow")?;
    match text(policy).ok_or_else(bad)? {
        "block" => Ok(ChannelOverflow::Block),
        "reject" => Ok(ChannelOverflow::Reject),
        "loss" => {
            let selector = argument(package, queue, "loss")
                .and_then(members)
                .and_then(|selector| match selector {
                    [only] => text(only),
                    _ => None,
                })
                .ok_or_else(bad)?;
            match selector {
                "head" => Ok(ChannelOverflow::Loss(LossSelector::Head)),
                "tail" => Ok(ChannelOverflow::Loss(LossSelector::Tail)),
                "new" => Ok(ChannelOverflow::Loss(LossSelector::New)),
                _ => Err(bad()),
            }
        }
        _ => Err(bad()),
    }
}

fn join(
    package: &CheckedPackageV2,
    id: &CheckedNodeId,
    key: NodeKey,
) -> Result<JoinDeclaration, LinkRefusal> {
    let bad = |member| malformed(id, member);
    let group = members(member_of_node(package, id, "join")?).ok_or_else(|| bad("join"))?;
    let policy = match named(group, "policy").and_then(text) {
        Some("all") => JoinPolicy::All,
        Some("any") => JoinPolicy::Any,
        Some("quorum") => JoinPolicy::Quorum(
            named(group, "count")
                .and_then(integer)
                .ok_or_else(|| bad("join"))?,
        ),
        Some("predicate") => JoinPolicy::Predicate(
            named(group, "predicate")
                .and_then(reference)
                .ok_or_else(|| bad("join"))?
                .clone(),
        ),
        _ => return Err(bad("join")),
    };
    let joined = members(member_of_node(package, id, "joined")?)
        .ok_or_else(|| bad("joined"))?
        .iter()
        .map(|label| text(label).map(Box::from).ok_or_else(|| bad("joined")))
        .collect::<Result<Vec<Box<str>>, _>>()?;
    let outstanding = match members(member_of_node(package, id, "outstanding")?)
        .ok_or_else(|| bad("outstanding"))?
    {
        [] => None,
        [rule] => match text(rule) {
            Some("continue") => Some(CheckedOutstanding::Continue),
            Some("cancel") => Some(CheckedOutstanding::Cancel),
            _ => return Err(bad("outstanding")),
        },
        _ => return Err(bad("outstanding")),
    };
    Ok(JoinDeclaration {
        control: id.clone(),
        key,
        policy,
        joined,
        outstanding,
    })
}

fn repeat(
    package: &CheckedPackageV2,
    id: &CheckedNodeId,
    key: NodeKey,
) -> Result<LoopDeclaration, LinkRefusal> {
    let bad = |member| malformed(id, member);
    let maximum =
        match members(member_of_node(package, id, "maximum")?).ok_or_else(|| bad("maximum"))? {
            [] => None,
            [count] => Some(integer(count).ok_or_else(|| bad("maximum"))?),
            _ => return Err(bad("maximum")),
        };
    let proof = members(member_of_node(package, id, "proof")?).ok_or_else(|| bad("proof"))?;
    let (invariant, variant) = if proof.is_empty() {
        (None, None)
    } else {
        let part = |name| {
            named(proof, name)
                .and_then(reference)
                .cloned()
                .ok_or_else(|| bad("proof"))
        };
        (Some(part("invariant")?), Some(part("variant")?))
    };
    Ok(LoopDeclaration {
        control: id.clone(),
        key,
        maximum,
        invariant,
        variant,
    })
}

fn await_control(
    package: &CheckedPackageV2,
    id: &CheckedNodeId,
    key: NodeKey,
) -> Result<AwaitDeclaration, LinkRefusal> {
    let bad = |member| malformed(id, member);
    let within = members(member_of_node(package, id, "within")?).ok_or_else(|| bad("within"))?;
    let bound = |name| {
        named(within, name)
            .and_then(integer)
            .ok_or_else(|| bad("within"))
    };
    let (lower, upper) = (bound("lower")?, bound("upper")?);
    let clock = text(member_of_node(package, id, "clock")?)
        .map(Box::from)
        .ok_or_else(|| bad("clock"))?;
    let checked =
        node(package, id).ok_or_else(|| LinkRefusal::UnreadableNode { node: id.clone() })?;
    let anchor = await_anchor(checked).map_err(LinkRefusal::View)?;
    Ok(AwaitDeclaration {
        control: id.clone(),
        key,
        lower,
        upper,
        clock,
        anchor: anchor.target.clone(),
    })
}
