//! `/corelib` (and optional `/cmil` alias) command registration.

use corelib_api::color;
use soulshale_plugin::prelude::*;

use crate::CoreLib;

pub const PERM_BASE: &str = "corelib.command";
pub const PERM_INFO: &str = "corelib.command.info";
pub const PERM_RELOAD: &str = "corelib.command.reload";
pub const PERM_LOCALE: &str = "corelib.command.locale";
pub const PERM_COLOR: &str = "corelib.command.color";
pub const PERM_VERSION: &str = "corelib.command.version";
pub const PERM_CLEARCACHE: &str = "corelib.command.clearcache";
pub const PERM_COMPAT: &str = "corelib.command.compatibility";

/// Registers permission nodes for `/corelib`.
pub fn register_permissions(load: &mut Load<CoreLib, soulshale_plugin::Concurrent>) -> Result<()> {
    load.permission(PERM_BASE, PermissionDefault::Op)?;
    load.permission(PERM_INFO, PermissionDefault::Op)?;
    load.permission(PERM_RELOAD, PermissionDefault::Op)?;
    load.permission(PERM_LOCALE, PermissionDefault::Op)?;
    load.permission(PERM_COLOR, PermissionDefault::Op)?;
    load.permission(PERM_VERSION, PermissionDefault::True)?;
    load.permission(PERM_CLEARCACHE, PermissionDefault::Op)?;
    load.permission(PERM_COMPAT, PermissionDefault::Op)?;
    Ok(())
}

/// Registers metadata for all `corelib.command*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg(PERM_BASE, "Truy cập lệnh gốc CoreLib", "Access base CoreLib command", "/cl", 2);
    reg(PERM_INFO, "Xem thông tin CoreLib", "View CoreLib info", "/cl", 2);
    reg(PERM_RELOAD, "Tải lại cấu hình CoreLib", "Reload CoreLib config", "/cl", 2);
    reg(PERM_LOCALE, "Kiểm tra bản dịch ngôn ngữ CoreLib", "Inspect CoreLib locale entries", "/cl", 2);
    reg(PERM_COLOR, "Thử nghiệm mã màu CoreLib", "Preview CoreLib color formatting", "/cl", 2);
    reg(PERM_VERSION, "Xem phiên bản CoreLib", "View CoreLib version", "/cl", 1);
    reg(PERM_CLEARCACHE, "Xóa và nạp lại bộ nhớ đệm CoreLib", "Clear and reload CoreLib caches", "/cl clearcache", 2);
    reg(PERM_COMPAT, "Kiểm tra tương thích ABI và tính năng CoreLib", "Run CoreLib compatibility diagnostics", "/cl compatibility", 2);
}

/// Builds a command tree rooted at `label` (`"corelib"` or `"cmil"`).
pub fn build_tree(label: &str) -> Command<CoreLib, soulshale_plugin::Concurrent> {
    type Cmd = Command<CoreLib, soulshale_plugin::Concurrent>;
    Cmd::literal(label)
        .requires(PERM_BASE)
        .executes(|plugin, _ctx, inv| send_info(plugin, inv))
        .then(
            Cmd::literal("info")
                .requires(PERM_INFO)
                .executes(|plugin, _ctx, inv| send_info(plugin, inv)),
        )
        .then(
            Cmd::literal("reload")
                .requires(PERM_RELOAD)
                .executes(|plugin, _ctx, inv| {
                    let st = plugin.reload_state();
                    let msg = st
                        .locale
                        .get("corelib.reloaded")
                        .unwrap_or_else(|| "{gcu}CoreLib reloaded!".to_owned());
                    inv.reply(&color::to_text(&msg, &st.color_options))?;
                    if let Some(warn) = &st.load_warning {
                        inv.reply(&color::to_text(
                            &format!("{{gcw}}Warning: {warn}"),
                            &st.color_options,
                        ))?;
                    }
                    Ok(1)
                }),
        )
        .then(
            Cmd::literal("clearcache")
                .requires(PERM_CLEARCACHE)
                .executes(|plugin, _ctx, inv| {
                    let st = plugin.reload_state();
                    let keys_s = st.locale.key_count().to_string();
                    let worlds_s = st.worlds.len().to_string();
                    let items_s = st.items.len().to_string();
                    let msg = st
                        .locale
                        .get_with_vars(
                            "corelib.cache_cleared",
                            &[("keys", &keys_s), ("worlds", &worlds_s), ("items", &items_s)],
                        )
                        .unwrap_or_else(|| {
                            format!(
                                "{{gcu}}Cleared and reloaded caches (locale_keys={keys_s}, worlds={worlds_s}, items={items_s})!"
                            )
                        });
                    inv.reply(&color::to_text(&msg, &st.color_options))?;
                    Ok(1)
                }),
        )
        .then(
            Cmd::literal("compatibility")
                .requires(PERM_COMPAT)
                .executes(|plugin, _ctx, inv| {
                    let st = plugin.state();
                    let is_vi = st.locale.language().starts_with("VI");
                    let header = st
                        .locale
                        .get("corelib.compat_header")
                        .unwrap_or_else(|| "{gcp}CoreLib compatibility check:".to_owned());
                    let color_probe = color::to_legacy_section("{#ff7357}OK", &st.color_options);
                    let color_ok = color_probe.contains('§');
                    let line = if is_vi {
                        format!(
                            "{{gcn}}• Dịch vụ: {{gcs}}{} v{} {{gcn}}| Màu Hex: {{gcs}}{} {{gcn}}| Ngôn ngữ: {{gcs}}{} {{gcn}}(primary={}, en_fallback={}) | Thế giới: {{gcs}}{} {{gcn}}| Vật phẩm: {{gcs}}{} {{gcn}}| Chặn checkItem: {{gcs}}{}",
                            corelib_api::SERVICE_NAME,
                            corelib_api::SERVICE_VERSION,
                            color_ok,
                            st.locale.language(),
                            st.locale.has_primary_file(),
                            st.locale.has_en_fallback(),
                            st.worlds.len(),
                            st.items.len(),
                            st.cmilib_config.block_check_item(),
                        )
                    } else {
                        format!(
                            "{{gcn}}• Service: {{gcs}}{} v{} {{gcn}}| HexColor: {{gcs}}{} {{gcn}}| Locale: {{gcs}}{} {{gcn}}(primary={}, en_fallback={}) | Worlds: {{gcs}}{} {{gcn}}| Items: {{gcs}}{} {{gcn}}| Block checkItem: {{gcs}}{}",
                            corelib_api::SERVICE_NAME,
                            corelib_api::SERVICE_VERSION,
                            color_ok,
                            st.locale.language(),
                            st.locale.has_primary_file(),
                            st.locale.has_en_fallback(),
                            st.worlds.len(),
                            st.items.len(),
                            st.cmilib_config.block_check_item(),
                        )
                    };
                    inv.reply(&color::to_text(&header, &st.color_options))?;
                    inv.reply(&color::to_text(&line, &st.color_options))?;
                    Ok(1)
                }),
        )
        .then(
            Cmd::literal("version")
                .requires(PERM_VERSION)
                .executes(|plugin, _ctx, inv| {
                    let st = plugin.state();
                    let msg = format!(
                        "{{gcp}}CoreLib {{gcs}}v{} {{gcn}}(ABI service {{gcs}}{} v{}{{gcn}})",
                        env!("CARGO_PKG_VERSION"),
                        corelib_api::SERVICE_NAME,
                        corelib_api::SERVICE_VERSION,
                    );
                    inv.reply(&color::to_text(&msg, &st.color_options))?;
                    Ok(1)
                }),
        )
        .then(
            Cmd::literal("locale")
                .requires(PERM_LOCALE)
                .executes(|plugin, _ctx, inv| {
                    let st = plugin.state();
                    let msg = format!(
                        "{{gcp}}Locale: {{gcs}}{} {{gcn}}| keys={{gcs}}{} {{gcn}}| primary={{gcs}}{} {{gcn}}| en_fallback={{gcs}}{}",
                        st.locale.language(),
                        st.locale.key_count(),
                        st.locale.has_primary_file(),
                        st.locale.has_en_fallback(),
                    );
                    inv.reply(&color::to_text(&msg, &st.color_options))?;
                    Ok(1)
                })
                .then(
                    Cmd::argument("key", ArgType::Word).executes(|plugin, _ctx, inv| {
                        let st = plugin.state();
                        let key = inv.string("key").unwrap_or("");
                        match st.locale.get(key) {
                            Some(val) => {
                                inv.reply(&color::to_text(&val, &st.color_options))?;
                                Ok(1)
                            }
                            None => {
                                let msg = st
                                    .locale
                                    .get_with_vars("corelib.locale_missing", &[("key", key)])
                                    .unwrap_or_else(|| format!("{{gcw}}Locale key not found: {key}"));
                                inv.reply(&color::to_text(&msg, &st.color_options))?;
                                Ok(0)
                            }
                        }
                    }),
                ),
        )
        .then(
            Cmd::literal("color").requires(PERM_COLOR).then(
                Cmd::argument("text", ArgType::GreedyString).executes(|plugin, _ctx, inv| {
                    let st = plugin.state();
                    let raw = inv.string("text").unwrap_or("");
                    inv.reply(&color::to_text(raw, &st.color_options))?;
                    Ok(1)
                }),
            ),
        )
}

fn send_info(plugin: &CoreLib, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let st = plugin.state();
    let cfg_label = st
        .config_source
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "defaults".to_owned());
    let summary = format!(
        "{{gcp}}[CoreLib v{}] {{gcn}}lang={{gcs}}{} {{gcn}}locale_keys={{gcs}}{} {{gcn}}worlds={{gcs}}{} {{gcn}}items={{gcs}}{} {{gcn}}checkItem_block={{gcs}}{} {{gcn}}officialHex={{gcs}}{} {{gcn}}quirkyHex={{gcs}}{} {{gcn}}cmil_alias={{gcs}}{} {{gcn}}cfg={{gcs}}{}",
        env!("CARGO_PKG_VERSION"),
        st.locale.language(),
        st.locale.key_count(),
        st.worlds.len(),
        st.items.len(),
        st.cmilib_config.block_check_item(),
        st.cmilib_config.colors.official_hex,
        st.cmilib_config.colors.quirky_hex,
        st.plugin_config.register_cmil_alias,
        cfg_label,
    );
    inv.reply(&color::to_text(&summary, &st.color_options))?;
    Ok(1)
}
