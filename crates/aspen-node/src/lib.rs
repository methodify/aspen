//! aspen-node — the node layer: bus store, session manager, delivery engine,
//! and the bus tools served to agents over the in-process MCP path.
//!
//! Bus semantics are plumb's, upgraded by pipe ownership (see
//! `docs/DESIGN.md` §4.2/§6): three delivery classes, send-order delivery,
//! no acks (the trail memorializes passively; the runtime's replay ack gives
//! proof of ingestion), and delivery notes at send time instead of silent
//! downgrades.

pub mod addr;
pub mod adoption;
pub mod apart;
pub mod artifacts;
pub mod asking;
pub mod attention;
pub mod authz;
pub mod backup;
pub mod backup_open;
pub mod backup_run;
pub mod backup_store;
pub mod boards;
pub mod caller;
pub mod catalog;
pub mod changes;
pub mod code;
pub mod consult;
pub mod copytools;
pub mod delivery;
pub mod federation;
pub mod feed;
pub mod fleet;
pub mod fleet_notice;
pub mod forget;
pub mod gitstate;
pub mod goals;
pub mod goback;
pub mod grove;
pub mod holders;
pub mod hoststats;
pub mod index;
pub mod instructions;
pub mod librarian;
pub mod library;
pub mod limits;
pub mod machine_notes;
pub mod mcc;
pub mod measure;
pub mod memory;
pub mod mesh;
pub mod migrate;
pub mod node;
pub mod notify;
pub mod nudge;
pub mod pending;
pub mod people;
pub mod permit;
pub mod pins;
pub mod place;
pub mod placeholders;
pub mod plugins;
pub mod procs;
pub mod project_goal;
pub mod project_memory;
pub mod projects;
pub mod projfiles;
pub mod push;
pub mod queue;
pub mod release;
pub mod replicate;
pub mod repobundle;
pub mod repomove;
pub mod required;
pub mod restore;
pub mod runtimes;
pub mod search;
pub mod servicing;
pub mod settings;
pub mod setup;
pub mod sidecopy;
pub mod signin;
pub mod skilllib;
pub mod skills;
pub mod sources;
pub mod standards;
pub mod standing;
pub mod steer;
pub mod still_here;
pub mod stops;
pub mod store;
pub mod take;
pub mod terms;
pub mod tls;
pub mod tools;
pub mod topology;
pub mod transfer;
pub mod trust;
pub mod truststore;
pub mod turn_cost;
pub mod waking;
pub mod watchdog;
pub mod when;
pub mod winfw;
pub mod work;
pub mod work_overview;
pub mod workspace;
pub mod worktree;

pub use node::{Node, SpawnOpts, TurnState};
pub use store::{BusStore, StoredMessage};
