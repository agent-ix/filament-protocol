// SPDX-License-Identifier: AGPL-3.0-or-later
//! Protocol identity newtypes. Owner chunk: **C-07**.
//!
//! This module is the closed identity vocabulary of the B consumer boundary. It
//! lands in one commit (COLLISION-3) so that no later chunk extends it
//! piecemeal: C-12, C-16, C-18 and C-26 consume these types and never add one.
//! A genuinely new protocol identity is a spec amendment to FR-002-AC-1 or
//! FR-003-AC-3, not a drive-by edit to this file.
//!
//! # Three invariants this module is responsible for
//!
//! **1. Identity is the producer's exact bytes.** Each newtype retains the
//! identity bytes offered by the producer unchanged — no trim, no case fold, no
//! Unicode normalisation, no UTF-8 requirement. B copies; B does not
//! canonicalise. (Canonicalisation of protocol *results* is a separate domain,
//! which these identities never reach.)
//!
//! **2. Display text is never identity.** Every identity also carries the
//! producer's human-readable display text. That text takes no part in `PartialEq`,
//! `Eq`, `Hash`, `PartialOrd` or `Ord`: two identities with equal bytes and
//! different display text are equal, and two with equal display text and
//! different bytes are not. No type here implements `FromStr` or `From<String>`,
//! so no display name can ever be promoted into an identity.
//!
//! **3. No two identities are interchangeable.** Each kind is its own `struct`,
//! never a type alias and never a shared generic over a marker, so passing a
//! [`crate::ids::SendId`] where a [`crate::ids::ReceiveId`] is expected is a compile error. The
//! `compile_fail` examples below are the proof, and they run under `cargo test`.
//!
//! # Public API boundary decision: this set is CLOSED, not `#[non_exhaustive]`
//!
//! [`crate::ids::IdentityKind`] is deliberately **not** `#[non_exhaustive]`, and neither is
//! any type in this module. This is a decision, not a derive default:
//!
//! * A `#[non_exhaustive]` enum forces every downstream `match` to carry a
//!   wildcard arm. A wildcard arm silently absorbs a variant added later — which
//!   is precisely the failure mode the owner directive on independently
//!   assertable refusals forbids. Keeping the enum closed means adding a
//!   seventeenth identity *breaks every consumer's match at compile time*, which
//!   is the intended cost of a spec amendment.
//! * The set is not a growth surface. It is the enumeration of FR-002-AC-1's
//!   thirteen linked identities plus FR-003-AC-3's registration, commit and
//!   recovery identities. Its authority is the specification, so it changes only
//!   when the specification changes, and then deliberately.
//! * The newtype `struct`s hold private fields and expose no public
//!   constructor other than [`crate::ids::SendId::new`]-shaped associated functions, so
//!   field-level source compatibility is already controlled without
//!   `#[non_exhaustive]`.
//!
//! # Proof that the newtypes are not interchangeable
//!
//! The positive control first: every constructor and every parameter type below
//! is correct when the matching identity is supplied, so each `compile_fail`
//! case that follows fails for the type mismatch and for nothing else.
//!
//! ```
//! use filament_protocol::ids::*;
//! fn definition(_: DefinitionId) {}
//! fn role_instance(_: RoleInstanceId) {}
//! fn workflow_instance(_: WorkflowInstanceId) {}
//! fn participant(_: ParticipantId) {}
//! fn component(_: ComponentId) {}
//! fn endpoint(_: EndpointId) {}
//! fn channel(_: ChannelId) {}
//! fn message(_: MessageId) {}
//! fn send(_: SendId) {}
//! fn receive(_: ReceiveId) {}
//! fn delivery(_: DeliveryId) {}
//! fn attempt(_: AttemptId) {}
//! fn effect(_: EffectId) {}
//! fn registration(_: RegistrationId) {}
//! fn commit(_: CommitId) {}
//! fn recovery(_: RecoveryId) {}
//! # let bounds = filament_exact::Bounds::new(
//! #     filament_exact::ValueLimits {
//! #         integer_bits: 64, decimal_digits: 64, scale_expansion: 64, text_input_bytes: 64,
//! #         text_scalars: 64, normalized_scalars: 64, unit_edges: 64, value_occurrences: 64,
//! #     },
//! #     filament_exact::Cancel::new(),
//! # );
//! # let context = fsl_eval::context::EvalContext::route_root(
//! #     &bounds,
//! #     filament_eval::StorageLimits::default(),
//! #     fsl_eval::context::StorageSettings {
//! #         builder: "storage.builder_bytes",
//! #         pending: "storage.pending_bytes",
//! #     },
//! # );
//!
//! definition(DefinitionId::new(b"d", "d", &context)?);
//! role_instance(RoleInstanceId::new(b"d", "d", &context)?);
//! workflow_instance(WorkflowInstanceId::new(b"d", "d", &context)?);
//! participant(ParticipantId::new(b"d", "d", &context)?);
//! component(ComponentId::new(b"d", "d", &context)?);
//! endpoint(EndpointId::new(b"d", "d", &context)?);
//! channel(ChannelId::new(b"d", "d", &context)?);
//! message(MessageId::new(b"d", "d", &context)?);
//! send(SendId::new(b"d", "d", &context)?);
//! receive(ReceiveId::new(b"d", "d", &context)?);
//! delivery(DeliveryId::new(b"d", "d", &context)?);
//! attempt(AttemptId::new(b"d", "d", &context)?);
//! effect(EffectId::new(b"d", "d", &context)?);
//! registration(RegistrationId::new(b"d", "d", &context)?);
//! commit(CommitId::new(b"d", "d", &context)?);
//! recovery(RecoveryId::new(b"d", "d", &context)?);
//! # Ok::<(), filament_exact::Stop>(())
//! ```
//!
//! Each case below supplies the neighbouring identity to the same parameter and
//! must not compile. The pairs form a closed cycle over all sixteen kinds, so
//! every identity appears once as the expected type and once as the wrong
//! argument.
//!
//! ```compile_fail
//! use filament_protocol::ids::{DefinitionId, RoleInstanceId};
//! fn takes(_: DefinitionId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(RoleInstanceId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{RoleInstanceId, WorkflowInstanceId};
//! fn takes(_: RoleInstanceId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(WorkflowInstanceId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{ParticipantId, WorkflowInstanceId};
//! fn takes(_: WorkflowInstanceId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(ParticipantId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{ComponentId, ParticipantId};
//! fn takes(_: ParticipantId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(ComponentId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{ComponentId, EndpointId};
//! fn takes(_: ComponentId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(EndpointId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{ChannelId, EndpointId};
//! fn takes(_: EndpointId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(ChannelId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{ChannelId, MessageId};
//! fn takes(_: ChannelId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(MessageId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{MessageId, SendId};
//! fn takes(_: MessageId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(SendId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{ReceiveId, SendId};
//! fn takes(_: SendId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(ReceiveId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{DeliveryId, ReceiveId};
//! fn takes(_: ReceiveId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(DeliveryId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{AttemptId, DeliveryId};
//! fn takes(_: DeliveryId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(AttemptId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{AttemptId, EffectId};
//! fn takes(_: AttemptId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(EffectId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{EffectId, RegistrationId};
//! fn takes(_: EffectId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(RegistrationId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{CommitId, RegistrationId};
//! fn takes(_: RegistrationId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(CommitId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{CommitId, RecoveryId};
//! fn takes(_: CommitId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(RecoveryId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::{DefinitionId, RecoveryId};
//! fn takes(_: RecoveryId) {}
//! # fn check(context: &fsl_eval::context::EvalContext<'_>) {
//! takes(DefinitionId::new(b"d", "d", context).unwrap());
//! # }
//! ```
//!
//! # Proof that display text cannot become an identity
//!
//! No identity parses from its rendered form, so a refusal, a log line or a
//! diagnostic can never be read back as a protocol identity:
//!
//! ```compile_fail
//! use filament_protocol::ids::SendId;
//! let _: SendId = "send-1".parse().unwrap();
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::SendId;
//! let _ = SendId::from(String::from("send-1"));
//! ```
//!
//! ```compile_fail
//! use filament_protocol::ids::ChannelId;
//! let _ = ChannelId::from("orders");
//! ```

use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use filament_exact::{Needed, PhysicalStop, Stop, StorageBox, StorageLease};
use fsl_eval::context::EvalContext;
use ix_trace_rs::implements;

/// Faithful `Debug` rendering of identity bytes that are not required to be
/// UTF-8. Debug output is for humans and takes no part in identity.
struct Escaped<'bytes>(&'bytes [u8]);

impl fmt::Debug for Escaped<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("b\"")?;
        for byte in self.0.iter().copied() {
            write!(formatter, "{}", byte.escape_ascii())?;
        }
        formatter.write_str("\"")
    }
}

struct RetainedIdentity {
    identity: Vec<u8>,
    display: String,
    _storage: StorageLease,
}

macro_rules! identities {
    ($( ($name:ident, $kind:ident, $keys:literal) ),* $(,)?) => {
        /// The closed set of linked identities this crate holds.
        ///
        /// Deliberately **not** `#[non_exhaustive]`: see the module-level
        /// decision. A consumer's `match` over this enum is exhaustive with no
        /// catch-all arm, so a seventeenth identity cannot be absorbed
        /// silently — it breaks the build, which is the intended signal that a
        /// specification amendment has occurred.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum IdentityKind {
            $(
                #[doc = $keys]
                $kind,
            )*
        }

        impl IdentityKind {
            /// Every kind in the closed set, in specification order.
            pub const ALL: &[IdentityKind] = &[ $( IdentityKind::$kind ),* ];

        }

        $(
            #[doc = $keys]
            ///
            /// Identity is the producer's exact bytes; the display text is
            /// carried alongside and never participates in equality, ordering or
            /// hashing. This type is distinct from every other identity in this
            /// module, so it cannot be passed where another identity is
            /// expected.
            #[derive(Clone)]
            pub struct $name {
                retained: StorageBox<RetainedIdentity>,
            }

            impl $name {
                #[implements("NFR-002-AC-1", "NFR-002-AC-2")]
                /// Retain a producer identity exactly as offered under the request owner.
                ///
                /// `identity` is copied byte for byte: it is not trimmed,
                /// case-folded, Unicode-normalised or required to be UTF-8.
                /// `display` is human-readable text only and has no authority
                /// to select, repair or establish this identity.
                pub fn new(
                    identity: &[u8],
                    display: &str,
                    context: &EvalContext<'_>,
                ) -> Result<Self, Stop> {
                    let bytes = identity.len().checked_add(display.len()).ok_or(
                        Stop::Physical(PhysicalStop::Capacity {
                            requested: Needed::Unrepresentable,
                        }),
                    )?;
                    let bytes = u64::try_from(bytes).map_err(|_| {
                        Stop::Physical(PhysicalStop::Capacity {
                            requested: Needed::Unrepresentable,
                        })
                    })?;
                    context.bounds().poll()?;
                    let storage = context.builder().reserve(bytes)?;
                    let mut identity_copy = Vec::new();
                    identity_copy.try_reserve_exact(identity.len()).map_err(|_| {
                        Stop::Physical(PhysicalStop::Allocation {
                            requested_bytes: identity.len(),
                        })
                    })?;
                    identity_copy.extend_from_slice(identity);
                    context.bounds().poll()?;
                    let mut display_copy = String::new();
                    display_copy.try_reserve_exact(display.len()).map_err(|_| {
                        Stop::Physical(PhysicalStop::Allocation {
                            requested_bytes: display.len(),
                        })
                    })?;
                    display_copy.push_str(display);
                    let retained = StorageBox::admitted(
                        RetainedIdentity {
                            identity: identity_copy,
                            display: display_copy,
                            _storage: storage,
                        },
                        context.bounds(),
                        context.builder(),
                    )?;
                    Ok(Self {
                        retained,
                    })
                }

                /// The producer's exact identity bytes.
                pub fn identity_bytes(&self) -> &[u8] {
                    &self.retained.identity
                }

                /// The producer's display text. Never an identity.
                pub fn display_text(&self) -> &str {
                    &self.retained.display
                }

                /// The kind this identity belongs to.
                pub fn kind(&self) -> IdentityKind {
                    IdentityKind::$kind
                }
            }

            // Equality, ordering and hashing are hand-written over the identity
            // bytes alone. Deriving them would silently make display text part
            // of identity and of every map lookup.
            impl PartialEq for $name {
                fn eq(&self, other: &Self) -> bool {
                    self.retained.identity == other.retained.identity
                }
            }

            impl Eq for $name {}

            impl PartialOrd for $name {
                fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                    Some(self.cmp(other))
                }
            }

            impl Ord for $name {
                fn cmp(&self, other: &Self) -> Ordering {
                    self.retained.identity.cmp(&other.retained.identity)
                }
            }

            impl Hash for $name {
                fn hash<H: Hasher>(&self, state: &mut H) {
                    self.retained.identity.hash(state);
                }
            }

            /// Human-readable rendering only. Changing it changes no identity,
            /// and nothing reads it back.
            impl fmt::Display for $name {
                fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    formatter.write_str(&self.retained.display)
                }
            }

            impl fmt::Debug for $name {
                fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    formatter
                        .debug_struct(stringify!($name))
                        .field("identity", &Escaped(&self.retained.identity))
                        .field("display", &self.retained.display)
                        .finish()
                }
            }
        )*
    };
}

identities![
    (
        DefinitionId,
        Definition,
        "Keys one authored protocol definition — the static declaration, including a static role authority, as distinct from any instance of it."
    ),
    (
        RoleInstanceId,
        RoleInstance,
        "Keys one runtime instance of a static role, distinct from the role definition and from the participant that fills it."
    ),
    (
        WorkflowInstanceId,
        WorkflowInstance,
        "Keys one concurrent workflow instance; two instances of the same definition never merge."
    ),
    (
        ParticipantId,
        Participant,
        "Keys the participant bound to a role instance, distinct from the role instance itself."
    ),
    (
        ComponentId,
        Component,
        "Keys one component export that owns endpoints."
    ),
    (
        EndpointId,
        Endpoint,
        "Keys one communication endpoint on a component, distinct from the channel it terminates."
    ),
    (
        ChannelId,
        Channel,
        "Keys one authored channel and its ordering and delivery premises."
    ),
    (
        MessageId,
        Message,
        "Keys one message occurrence carried by a channel, distinct from its send and its receive."
    ),
    (
        SendId,
        Send,
        "Keys one send event; a send is never its paired receive."
    ),
    (
        ReceiveId,
        Receive,
        "Keys one receive event; a receive is never its paired send."
    ),
    (
        DeliveryId,
        Delivery,
        "Keys one delivery of a message. Duplicate deliveries of the same message retain distinct delivery identities."
    ),
    (
        AttemptId,
        Attempt,
        "Keys one operation attempt. Failed, timed-out, duplicate and successful attempts remain distinct."
    ),
    (
        EffectId,
        Effect,
        "Keys one business effect, distinct from the attempt that produced it."
    ),
    (
        RegistrationId,
        Registration,
        "Keys one compensation registration (FR-003-AC-3), distinct from the effect it compensates and from the commit that bounds it."
    ),
    (
        CommitId,
        Commit,
        "Keys one commit (FR-003-AC-3) whose ordering constrains registration and compensation."
    ),
    (
        RecoveryId,
        Recovery,
        "Keys one recovery obligation (FR-003-AC-3), distinct from the registration and from the attempts that pursue it."
    ),
];
