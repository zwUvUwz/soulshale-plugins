//! `/bm` and `/bluemap` command tree and permission registration.

use soulshale_plugin::prelude::*;

use crate::engine::{MapMarker, Position3D};
use crate::{BlueMapPlugin, PLUGIN_ID};

pub const PERM_ADMIN: &str = "bluemap.admin";
pub const PERM_VIEW: &str = "bluemap.view";
pub const PERM_RELOAD: &str = "bluemap.reload";
pub const PERM_RENDER: &str = "bluemap.render";
pub const PERM_MARKERS: &str = "bluemap.markers";

/// Registers all BlueMap permission nodes with the host.
pub fn register_permissions(
    load: &mut Load<BlueMapPlugin, soulshale_plugin::Concurrent>,
) -> Result<()> {
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    load.permission(PERM_VIEW, PermissionDefault::True)?;
    load.permission(PERM_RELOAD, PermissionDefault::Op)?;
    load.permission(PERM_RENDER, PermissionDefault::Op)?;
    load.permission(PERM_MARKERS, PermissionDefault::Op)?;
    Ok(())
}

/// Registers permission metadata (Vietnamese + English) with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg(
        PERM_ADMIN,
        "Toàn quyền quản trị BlueMap",
        "Full BlueMap administrator access",
        "/bluemap",
        2,
    );
    reg(
        PERM_VIEW,
        "Xem đường dẫn bản đồ web BlueMap",
        "View BlueMap web map URL and status",
        "/bluemap url",
        0,
    );
    reg(
        PERM_RELOAD,
        "Tải lại cấu hình BlueMap",
        "Reload BlueMap configuration files",
        "/bluemap reload",
        2,
    );
    reg(
        PERM_RENDER,
        "Điều khiển render bản đồ BlueMap",
        "Trigger, pause, or resume BlueMap rendering",
        "/bluemap render",
        2,
    );
    reg(
        PERM_MARKERS,
        "Quản lý điểm đánh dấu (marker) BlueMap",
        "Add, list, or remove BlueMap markers",
        "/bluemap markers",
        2,
    );
}

/// Registers `/bm` and `/bluemap`.
pub fn register_commands(
    load: &mut Load<BlueMapPlugin, soulshale_plugin::Concurrent>,
) -> Result<()> {
    for alias in ["bm", "bluemap"] {
        load.command(build_tree(alias))?;
    }
    Ok(())
}

fn build_tree(name: &str) -> Command<BlueMapPlugin, soulshale_plugin::Concurrent> {
    type Cmd = Command<BlueMapPlugin, soulshale_plugin::Concurrent>;
    Cmd::literal(name)
        .executes(|plugin, _ctx, inv| handle_status(plugin, inv))
        .then(Cmd::literal("status").executes(|plugin, _ctx, inv| handle_status(plugin, inv)))
        .then(
            Cmd::literal("help")
                .executes(|plugin, _ctx, inv| {
                    inv.reply(&Text::mini(&plugin.i18n.raw("cmd.help")))?;
                    Ok(1)
                }),
        )
        .then(
            Cmd::literal("version")
                .executes(|plugin, _ctx, inv| handle_version(plugin, inv)),
        )
        .then(
            Cmd::literal("url")
                .requires(PERM_VIEW)
                .executes(|plugin, _ctx, inv| handle_url(plugin, inv)),
        )
        .then(
            Cmd::literal("maps")
                .requires(PERM_VIEW)
                .executes(|plugin, _ctx, inv| handle_maps(plugin, inv)),
        )
        .then(
            Cmd::literal("reload")
                .requires(PERM_RELOAD)
                .executes(|plugin, _ctx, inv| handle_reload(plugin, inv)),
        )
        .then(
            Cmd::literal("render")
                .requires(PERM_RENDER)
                .executes(|plugin, _ctx, inv| handle_render(plugin, inv, None, None))
                .then(
                    Cmd::argument("map", ArgType::Word)
                        .executes(|plugin, _ctx, inv| {
                            handle_render(plugin, inv, inv.string("map"), None)
                        })
                        .then(
                            Cmd::argument("radius", ArgType::Integer { min: Some(1), max: Some(12) })
                                .suggests(|_, _, _| Ok(vec!["4".into(), "6".into(), "8".into(), "12".into()]))
                                .executes(|plugin, _ctx, inv| {
                                    handle_render(
                                        plugin,
                                        inv,
                                        inv.string("map"),
                                        inv.int("radius").map(|r| r as i32),
                                    )
                                }),
                        ),
                ),
        )
        .then(
            Cmd::literal("storage")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| handle_storage(plugin, inv))
                .then(Cmd::literal("prune").executes(|plugin, _ctx, inv| {
                    let removed = plugin.engine.prune_storage();
                    let rs = removed.to_string();
                    inv.reply(&Text::mini(&plugin.i18n.get("cmd.prune_ok", &[("removed", &rs)])))?;
                    Ok(1)
                }))
                .then(Cmd::literal("compact").executes(|plugin, _ctx, inv| {
                    let r1 = plugin.engine.tiles().compact_store();
                    let r2 = plugin.engine.meshes().compact();
                    match (r1, r2) {
                        (Ok(()), Ok(())) => {
                            let (_, _, db) = plugin.engine.storage_stats();
                            let m = plugin.engine.meshes().storage_stats();
                            let kb = format!("{:.1}", (db.db_bytes + m.db_bytes) as f64 / 1024.0);
                            inv.reply(&Text::mini(&plugin.i18n.get(
                                "cmd.compact_ok",
                                &[("regions", &(db.region_rows + m.region_rows).to_string()), ("kb", &kb)],
                            )))?;
                            Ok(1)
                        }
                        (Err(e), _) | (_, Err(e)) => {
                            inv.reply(&Text::mini(&plugin.i18n.get("errors.failed", &[("err", &e)])))?;
                            Ok(0)
                        }
                    }
                })),
        )
        .then(
            Cmd::literal("atlas")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| handle_atlas_status(plugin, inv))
                .then(Cmd::literal("rebuild").executes(|plugin, _ctx, inv| {
                    let core = plugin.engine.config().core;
                    match plugin.engine.meshes().rebuild_assets(plugin.engine.data_dir(), &core) {
                        Ok((tiles, hash, _)) => {
                            inv.reply(&Text::mini(&plugin.i18n.get(
                                "cmd.atlas_rebuilt",
                                &[("tiles", &tiles.to_string()), ("hash", &hash)],
                            )))?;
                            Ok(1)
                        }
                        Err(err) => {
                            inv.reply(&Text::mini(&plugin.i18n.get("errors.failed", &[("err", &err)])))?;
                            Ok(0)
                        }
                    }
                })),
        )
        .then(
            Cmd::literal("purge")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| handle_purge(plugin, inv, None))
                .then(
                    Cmd::argument("map", ArgType::Word).executes(|plugin, _ctx, inv| {
                        handle_purge(plugin, inv, inv.string("map"))
                    }),
                ),
        )
        .then(
            Cmd::literal("pause")
                .requires(PERM_RENDER)
                .executes(|plugin, _ctx, inv| {
                    plugin.engine.set_paused(true);
                    inv.reply(&Text::mini(&plugin.i18n.raw("cmd.pause")))?;
                    Ok(1)
                }),
        )
        .then(
            Cmd::literal("resume")
                .requires(PERM_RENDER)
                .executes(|plugin, _ctx, inv| {
                    plugin.engine.set_paused(false);
                    inv.reply(&Text::mini(&plugin.i18n.raw("cmd.resume")))?;
                    Ok(1)
                }),
        )
        .then(
            Cmd::literal("markers")
                .requires(PERM_MARKERS)
                .executes(|plugin, _ctx, inv| handle_markers_list(plugin, inv, None))
                .then(
                    Cmd::literal("list")
                        .executes(|plugin, _ctx, inv| handle_markers_list(plugin, inv, None))
                        .then(
                            Cmd::argument("map", ArgType::Word).executes(|plugin, _ctx, inv| {
                                handle_markers_list(plugin, inv, inv.string("map"))
                            }),
                        ),
                )
                .then(
                    Cmd::literal("add").then(
                        Cmd::argument("map", ArgType::Word).then(
                            Cmd::argument("id", ArgType::Word).then(
                                Cmd::argument("x", ArgType::Double { min: None, max: None }).then(
                                    Cmd::argument("y", ArgType::Double { min: None, max: None })
                                        .then(
                                            Cmd::argument(
                                                "z",
                                                ArgType::Double {
                                                    min: None,
                                                    max: None,
                                                },
                                            )
                                            .executes(|plugin, _ctx, inv| {
                                                handle_markers_add(plugin, inv, None)
                                            })
                                            .then(
                                                Cmd::argument("label", ArgType::GreedyString)
                                                    .executes(|plugin, _ctx, inv| {
                                                        handle_markers_add(
                                                            plugin,
                                                            inv,
                                                            inv.string("label"),
                                                        )
                                                    }),
                                            ),
                                        ),
                                ),
                            ),
                        ),
                    ),
                )
                .then(
                    Cmd::literal("remove").then(
                        Cmd::argument("map", ArgType::Word).then(
                            Cmd::argument("id", ArgType::Word)
                                .executes(|plugin, _ctx, inv| handle_markers_remove(plugin, inv)),
                        ),
                    ),
                ),
        )
}

fn handle_version(plugin: &BlueMapPlugin, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    inv.reply(&Text::mini(&plugin.i18n.get(
        "cmd.version",
        &[("plugin_id", PLUGIN_ID), ("version", env!("CARGO_PKG_VERSION"))],
    )))?;
    Ok(1)
}

fn handle_url(plugin: &BlueMapPlugin, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    if let Some(url) = plugin.engine.server_url() {
        inv.reply(&Text::mini(&plugin.i18n.get("cmd.url", &[("url", &url)])))?;
        Ok(1)
    } else {
        inv.reply(&Text::mini(&plugin.i18n.raw("cmd.url_disabled")))?;
        Ok(0)
    }
}

fn handle_status(plugin: &BlueMapPlugin, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let cfg = plugin.engine.config();
    let rs = plugin.engine.render_status();
    let url = plugin
        .engine
        .server_url()
        .unwrap_or_else(|| "disabled".to_owned());
    let state_s = if rs.paused {
        plugin.i18n.raw("cmd.state_paused")
    } else {
        plugin.i18n.raw("cmd.state_active")
    };
    let players_s = plugin.engine.player_count().to_string();
    let maps_s = cfg.maps.len().to_string();
    let threads_s = rs.active_threads.to_string();
    let queued_s = rs.queued_regions.to_string();
    let rendered_s = rs.rendered_regions.to_string();
    let msg = plugin.i18n.get(
        "cmd.status",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("url", &url),
            ("players", &players_s),
            ("maps", &maps_s),
            ("state", &state_s),
            ("threads", &threads_s),
            ("queued", &queued_s),
            ("rendered", &rendered_s),
        ],
    );
    inv.reply(&Text::mini(&msg))?;
    Ok(1)
}

fn handle_maps(plugin: &BlueMapPlugin, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let entries = plugin.engine.maps_api_payload();
    let count_s = entries.len().to_string();
    let mut out = plugin.i18n.get("cmd.maps_header", &[("count", &count_s)]);
    for m in entries {
        let players_s = m.online_players.to_string();
        let markers_s = m.marker_count.to_string();
        let regions_s = m.cached_regions.to_string();
        out.push_str(&plugin.i18n.get(
            "cmd.maps_entry",
            &[
                ("id", &m.config.id),
                ("dimension", &m.config.dimension),
                ("players", &players_s),
                ("markers", &markers_s),
                ("regions", &regions_s),
            ],
        ));
    }
    inv.reply(&Text::mini(&out))?;
    Ok(1)
}

fn handle_reload(plugin: &BlueMapPlugin, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let cfg = plugin.engine.reload_config();
    plugin.i18n.reload();
    let maps_s = cfg.maps.len().to_string();
    let warns_s = cfg.warnings.len().to_string();
    inv.reply(&Text::mini(&plugin.i18n.get(
        "cmd.reload_ok",
        &[("maps", &maps_s), ("warnings", &warns_s)],
    )))?;
    Ok(1)
}

fn handle_render(
    plugin: &BlueMapPlugin,
    inv: &soulshale_plugin::Invocation<'_>,
    map: Option<&str>,
    radius_override: Option<i32>,
) -> Result<i32> {
    let radius = radius_override
        .unwrap_or_else(|| plugin.engine.config().storage.initial_render_radius)
        .clamp(1, 12);
    let queued = plugin.engine.queue_render(map);
    let worlds_hit = crate::tiles::schedule_world_spawn_render(
        std::sync::Arc::clone(&plugin.engine),
        map,
        radius,
    );
    let target = map
        .map(str::to_owned)
        .unwrap_or_else(|| plugin.i18n.raw("cmd.all_maps"));
    let queued_s = queued.to_string();
    let worlds_s = worlds_hit.to_string();
    let rad_s = radius.to_string();
    inv.reply(&Text::mini(&plugin.i18n.get(
        "cmd.render_queued",
        &[
            ("target", &target),
            ("queued", &queued_s),
            ("worlds", &worlds_s),
            ("radius", &rad_s),
        ],
    )))?;
    Ok(1)
}

fn handle_storage(plugin: &BlueMapPlugin, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let (ram, ram_cap, db) = plugin.engine.storage_stats();
    let m = plugin.engine.meshes().storage_stats();
    let db_kb = format!("{:.1}", db.db_bytes as f64 / 1024.0);
    let wal_kb = format!("{:.1}", db.wal_bytes as f64 / 1024.0);
    let ratio = format!("{:.2}x", db.compression_ratio);
    let m_kb = format!("{:.1}", m.db_bytes as f64 / 1024.0);
    let m_ratio = format!("{:.2}x", m.compression_ratio);
    inv.reply(&Text::mini(&plugin.i18n.get(
        "cmd.storage_stats",
        &[
            ("ram", &ram.to_string()),
            ("ram_cap", &ram_cap.to_string()),
            ("db_tiles", &db.db_tiles.to_string()),
            ("regions", &db.region_rows.to_string()),
            ("db_kb", &db_kb),
            ("wal_kb", &wal_kb),
            ("ratio", &ratio),
            ("skipped", &db.skipped_writes.to_string()),
            ("pruned", &db.pruned_rows.to_string()),
            ("mesh_chunks", &m.mesh_chunks.to_string()),
            ("mesh_regions", &m.region_rows.to_string()),
            ("mesh_kb", &m_kb),
            ("max_mb", &m.max_db_mb.to_string()),
            ("mesh_ratio", &m_ratio),
        ],
    )))?;
    Ok(1)
}

fn handle_atlas_status(plugin: &BlueMapPlugin, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    if let Some(a) = plugin.engine.meshes().assets() {
        inv.reply(&Text::mini(&plugin.i18n.get(
            "cmd.atlas_status",
            &[
                ("tiles", &a.atlas.tiles.len().to_string()),
                ("dim", &format!("{}x{}", a.atlas.width, a.atlas.height)),
                ("hash", &a.atlas.hash),
            ],
        )))?;
        Ok(1)
    } else {
        inv.reply(&Text::mini(&plugin.i18n.raw("cmd.atlas_missing")))?;
        Ok(0)
    }
}

fn handle_purge(
    plugin: &BlueMapPlugin,
    inv: &soulshale_plugin::Invocation<'_>,
    map: Option<&str>,
) -> Result<i32> {
    let removed = plugin.engine.purge_tiles(map);
    let target = map
        .map(str::to_owned)
        .unwrap_or_else(|| plugin.i18n.raw("cmd.all_maps"));
    inv.reply(&Text::mini(&plugin.i18n.get(
        "cmd.purge_ok",
        &[("target", &target), ("removed", &removed.to_string())],
    )))?;
    Ok(1)
}

fn handle_markers_list(
    plugin: &BlueMapPlugin,
    inv: &soulshale_plugin::Invocation<'_>,
    map: Option<&str>,
) -> Result<i32> {
    let target = map
        .map(str::to_owned)
        .or_else(|| plugin.engine.config().maps.first().map(|m| m.id.clone()))
        .unwrap_or_else(|| "overworld".to_owned());
    let list = plugin.engine.list_markers(&target);
    let count_s = list.len().to_string();
    let mut out = plugin.i18n.get(
        "cmd.markers_header",
        &[("target", &target), ("count", &count_s)],
    );
    for m in list {
        let xs = format!("{:.0}", m.position.x);
        let ys = format!("{:.0}", m.position.y);
        let zs = format!("{:.0}", m.position.z);
        out.push_str(&plugin.i18n.get(
            "cmd.markers_entry",
            &[
                ("id", &m.id),
                ("label", &m.label),
                ("x", &xs),
                ("y", &ys),
                ("z", &zs),
            ],
        ));
    }
    inv.reply(&Text::mini(&out))?;
    Ok(1)
}

fn handle_markers_add(
    plugin: &BlueMapPlugin,
    inv: &soulshale_plugin::Invocation<'_>,
    label_opt: Option<&str>,
) -> Result<i32> {
    let (Some(map), Some(id)) = (inv.string("map"), inv.string("id")) else {
        inv.reply(&Text::mini(&plugin.i18n.raw("cmd.markers_add_usage")))?;
        return Ok(0);
    };
    let x = inv.float("x").unwrap_or(0.0);
    let y = inv.float("y").unwrap_or(64.0);
    let z = inv.float("z").unwrap_or(0.0);
    let marker = MapMarker {
        id: id.to_owned(),
        set: "poi".to_owned(),
        label: label_opt.unwrap_or(id).to_owned(),
        marker_type: "poi".to_owned(),
        position: Position3D { x, y, z },
        detail: String::new(),
        color: "#38bdf8".to_owned(),
        listed: true,
        updated_at: String::new(),
    };
    match plugin.engine.upsert_marker(map, marker) {
        Ok(saved) => {
            let xs = format!("{x:.1}");
            let ys = format!("{y:.1}");
            let zs = format!("{z:.1}");
            inv.reply(&Text::mini(&plugin.i18n.get(
                "cmd.markers_add_ok",
                &[("id", &saved.id), ("map", map), ("x", &xs), ("y", &ys), ("z", &zs)],
            )))?;
            Ok(1)
        }
        Err(err) => {
            let err_s = err.to_string();
            inv.reply(&Text::mini(&plugin.i18n.get("errors.failed", &[("err", &err_s)])))?;
            Ok(0)
        }
    }
}

fn handle_markers_remove(
    plugin: &BlueMapPlugin,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let (Some(map), Some(id)) = (inv.string("map"), inv.string("id")) else {
        inv.reply(&Text::mini(&plugin.i18n.raw("cmd.markers_remove_usage")))?;
        return Ok(0);
    };
    match plugin.engine.remove_marker(map, id) {
        Ok(true) => {
            inv.reply(&Text::mini(&plugin.i18n.get(
                "cmd.markers_remove_ok",
                &[("id", id), ("map", map)],
            )))?;
            Ok(1)
        }
        Ok(false) => {
            inv.reply(&Text::mini(&plugin.i18n.get(
                "cmd.markers_not_found",
                &[("id", id), ("map", map)],
            )))?;
            Ok(0)
        }
        Err(err) => {
            let err_s = err.to_string();
            inv.reply(&Text::mini(&plugin.i18n.get("errors.failed", &[("err", &err_s)])))?;
            Ok(0)
        }
    }
}
