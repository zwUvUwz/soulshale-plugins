//! All 25 built-in native Rust expansions providing config compatibility with every
//! `Expansion-*.jar` installed on production.

pub mod bridges;
pub mod core_server;
pub mod formatting;

use crate::registry::ExpansionRegistry;

/// Exact list of all 25 built-in expansion identifiers.
pub const BUILTIN_EXPANSION_IDS: [&str; 25] = [
    // Core/Server (11)
    "player",
    "server",
    "servertime",
    "localtime",
    "world",
    "statistic",
    "advancements",
    "armor",
    "teams",
    "playerlist",
    "playertime",
    // Formatting/Math (6)
    "math",
    "animations",
    "gradient",
    "tinify",
    "ascii",
    "unicode",
    // Service-Delegated Bridges (8)
    "luckperms",
    "vault",
    "pointsapi",
    "chunky",
    "playerstats",
    "spark",
    "viaversion",
    "worldguard",
];

/// Bridge namespaces owned by separate plugins (`permcore`, `vaultcore`,
/// `pointledger`, `chunkforge`). Registered at `ServicePriority::Low` on
/// `soulshale.services` so dedicated plugins take precedence when loaded while
/// still responding cleanly through `placeholderhub` when absent.
pub const DELEGATED_LOW_PRIORITY_IDS: [&str; 4] = ["luckperms", "vault", "pointsapi", "chunky"];

/// Registers all 25 built-in expansions in `registry`.
pub fn register_all(registry: &ExpansionRegistry) {
    core_server::register(registry);
    formatting::register(registry);
    bridges::register(registry);
}
