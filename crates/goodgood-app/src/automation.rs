//! Read-only access for AI clients over the Model Context Protocol.
//!
//! An AI client starts `goodgood --mcp`, the bridge, and speaks MCP with it
//! over its standard input and output (`mcp`). The bridge turns each tool
//! call into a `Query` (`tools`) and asks the running GoodGood over a local
//! pipe (`protocol`); the instance answers from what it has already measured
//! (`answers`), without sampling again. The answers are their own types, not
//! the collection layer's, so that renaming an internal field does not
//! change what clients read; what they leave out on purpose (command lines,
//! accounts, connections) is listed in `answers`.
//!
//! Process action proposals are checked and kept by the instance (`actions`).
//! Only the user's acceptance in GoodGood lets the bridge run one, with the
//! client's own rights.
//!
//! The transport is the host's: a named pipe on Windows.

pub mod actions;
pub mod answers;
pub mod format;
pub mod mcp;
pub mod protocol;
pub mod tools;
