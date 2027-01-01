//! Configuration, direct `Vault/config.yml` & `Vault/messages/messages_*.yml` loader,
//! and amount formatting utilities.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_yaml::Value as YamlValue;
use soulshale_plugin::Text;

/// Fixed-point decimal scale: 1.0000 = `10_000` micro-units (`10^-4`).
pub const MICRO_SCALE: i128 = 10_000;

/// Plugin configuration matching `Vault/config.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct VaultConfig {
    /// Reported plugin version.
    pub plugin_version: String,
    /// Active message language code (e.g. `"en"`, `"es"`).
    pub language: String,
    /// Currency formatting settings.
    pub currency: CurrencyConfig,
    /// Optional per-world balance separation.
    pub world_balances: WorldBalancesConfig,
    /// Allow generating offline UUIDs for unseen names.
    #[serde(rename = "offline-uuid-fallback")]
    pub offline_uuid_fallback: bool,
    /// Update notification toggle.
    pub update_check: bool,
    /// `/pay` chest GUI settings.
    pub pay_menu: PayMenuConfig,
    /// Offline charge delivery settings.
    pub pay_pending: PayPendingConfig,
    /// `/pay` and charge amount limits.
    pub pay_limits: PayLimitsConfig,
    /// Progressive / flat-tier transaction tax for `/pay` transfers.
    pub pay_tax: PayTaxConfig,
    /// Loan engine configuration.
    pub loans: LoansConfig,
    /// Optional path to legacy `Vault` folder for migration/config loading.
    pub vault_dir: Option<String>,
}

impl Default for VaultConfig {
    fn default() -> Self {
        Self {
            plugin_version: "1.7.0".to_owned(),
            language: "en".to_owned(),
            currency: CurrencyConfig::default(),
            world_balances: WorldBalancesConfig::default(),
            offline_uuid_fallback: true,
            update_check: false,
            pay_menu: PayMenuConfig::default(),
            pay_pending: PayPendingConfig::default(),
            pay_limits: PayLimitsConfig::default(),
            pay_tax: PayTaxConfig::default(),
            loans: LoansConfig::default(),
            vault_dir: None,
        }
    }
}

/// Currency display settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CurrencyConfig {
    /// Display symbol (supports `&` legacy codes).
    pub symbol: String,
    /// `"prefix"` or `"suffix"`.
    pub position: String,
    /// Whether to place a space between number and symbol.
    pub space: bool,
    /// Format mode (`"auto"`, `"fixed"`, `"commas"`).
    pub format: String,
    /// Singular currency name for `Economy::currency_name`.
    pub singular: String,
    /// Plural currency name for `Economy::currency_name`.
    pub plural: String,
    /// Abbreviation settings for `%vault_eco_balance_short%`.
    pub abbreviate: AbbreviateConfig,
}

impl Default for CurrencyConfig {
    fn default() -> Self {
        Self {
            symbol: "$".to_owned(),
            position: "suffix".to_owned(),
            space: true,
            format: "auto".to_owned(),
            singular: "dollar".to_owned(),
            plural: "dollars".to_owned(),
            abbreviate: AbbreviateConfig::default(),
        }
    }
}

/// Abbreviation settings for short balance display.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AbbreviateConfig {
    /// Whether `economy.format()` uses abbreviated output by default.
    pub enabled: bool,
    /// Decimal places for abbreviated numbers.
    pub decimals: usize,
    /// Suffix strings for powers of 1000.
    pub suffix: AbbreviateSuffix,
}

impl Default for AbbreviateConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            decimals: 1,
            suffix: AbbreviateSuffix::default(),
        }
    }
}

/// Single transaction tax bracket (`up_to: null` = open-ended top tier).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaxBracket {
    /// Upper threshold of this bracket (inclusive); `None` means no upper cap.
    #[serde(default)]
    pub up_to: Option<f64>,
    /// Tax rate in percent (`0.0..=100.0`, e.g. `2.5` = `2.5%`).
    #[serde(default)]
    pub rate: f64,
}

/// Tax calculation strategy across brackets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaxMode {
    /// Marginal brackets (like income tax): only the slice inside each tier is taxed at that rate.
    #[default]
    Progressive,
    /// Whole transaction is taxed at the rate of the first bracket whose `up_to >= amount`.
    FlatTier,
}

/// Configurable transaction tax for `/pay` transfers (`pay_tax:` in `Vault/config.yml`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PayTaxConfig {
    /// Enable transaction tax (defaults to `false` so existing servers stay unchanged).
    pub enabled: bool,
    /// Strategy: `progressive` (marginal slices) or `flat_tier`.
    pub mode: TaxMode,
    /// Permission bypassing transaction tax.
    pub exempt_permission: String,
    /// Optional treasury/sink player name or UUID; empty = burn fee (anti-inflation).
    pub sink_account: String,
    /// Ordered tax brackets by `up_to`.
    pub brackets: Vec<TaxBracket>,
}

impl Default for PayTaxConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: TaxMode::Progressive,
            exempt_permission: "vaultcore.pay.tax_exempt".to_owned(),
            sink_account: String::new(),
            brackets: vec![
                TaxBracket { up_to: Some(100.0), rate: 0.0 },
                TaxBracket { up_to: Some(1_000.0), rate: 2.0 },
                TaxBracket { up_to: Some(10_000.0), rate: 5.0 },
                TaxBracket { up_to: None, rate: 8.0 },
            ],
        }
    }
}

/// Computes `(net_micros, fee_micros)` for `gross_micros` under `cfg`.
#[must_use]
pub fn compute_tax_micros(gross_micros: i128, cfg: &PayTaxConfig) -> (i128, i128) {
    if !cfg.enabled || gross_micros <= 0 || cfg.brackets.is_empty() {
        return (gross_micros.max(0), 0);
    }
    let gross = (gross_micros as f64) / (MICRO_SCALE as f64);
    let fee_f64 = match cfg.mode {
        TaxMode::FlatTier => {
            let rate = cfg
                .brackets
                .iter()
                .find(|b| b.up_to.is_none_or(|cap| gross <= cap))
                .map_or(0.0, |b| if b.rate.is_finite() { b.rate.clamp(0.0, 100.0) } else { 0.0 });
            gross * rate / 100.0
        }
        TaxMode::Progressive => {
            let mut prev_cap = 0.0_f64;
            let mut fee = 0.0_f64;
            for b in &cfg.brackets {
                let rate = if b.rate.is_finite() { b.rate.clamp(0.0, 100.0) } else { 0.0 };
                let upper = b.up_to.unwrap_or(f64::INFINITY);
                if gross <= prev_cap {
                    break;
                }
                let slice = (gross.min(upper) - prev_cap).max(0.0);
                fee += slice * rate / 100.0;
                if upper.is_infinite() {
                    break;
                }
                prev_cap = upper;
            }
            fee
        }
    };
    let fee_micros = ((fee_f64 * (MICRO_SCALE as f64)).round() as i128).clamp(0, gross_micros);
    (gross_micros - fee_micros, fee_micros)
}

/// Suffixes for k/m/b/t abbreviations.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AbbreviateSuffix {
    /// Thousand suffix.
    pub k: String,
    /// Million suffix.
    pub m: String,
    /// Billion suffix.
    pub b: String,
    /// Trillion suffix.
    pub t: String,
}

impl Default for AbbreviateSuffix {
    fn default() -> Self {
        Self {
            k: "k".to_owned(),
            m: "m".to_owned(),
            b: "b".to_owned(),
            t: "t".to_owned(),
        }
    }
}

/// Per-world separate balances config.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldBalancesConfig {
    /// Worlds listed here maintain their own separate ledger namespace.
    pub separate_worlds: Vec<String>,
}

impl WorldBalancesConfig {
    /// Resolves the canonical storage world key (`""` for the global economy).
    pub fn resolve_world(&self, world: &str) -> String {
        if world.is_empty() {
            return String::new();
        }
        if self
            .separate_worlds
            .iter()
            .any(|w| w.eq_ignore_ascii_case(world))
        {
            world.to_ascii_lowercase()
        } else {
            String::new()
        }
    }
}

/// `/pay` chest GUI settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PayMenuConfig {
    /// Inventory size (multiple of 9, 9..=54).
    pub size: u32,
    /// Show the viewing player's own head in the list.
    pub show_self: bool,
}

impl Default for PayMenuConfig {
    fn default() -> Self {
        Self {
            size: 27,
            show_self: false,
        }
    }
}

impl PayMenuConfig {
    /// Normalized row count (1..=6).
    pub fn rows(&self) -> u32 {
        (self.size / 9).clamp(1, 6)
    }

    /// Normalized slot count (9..=54).
    pub fn slots(&self) -> u32 {
        self.rows() * 9
    }
}

/// Offline pending charge delivery settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PayPendingConfig {
    /// Maximum requests delivered per join.
    pub max_on_join: usize,
}

impl Default for PayPendingConfig {
    fn default() -> Self {
        Self { max_on_join: 5 }
    }
}

/// Pay/charge amount limits (`<= 0` disables).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PayLimitsConfig {
    /// Minimum allowed amount.
    pub min: f64,
    /// Maximum allowed amount.
    pub max: f64,
}

impl Default for PayLimitsConfig {
    fn default() -> Self {
        Self {
            min: 1.0,
            max: 100_000.0,
        }
    }
}

/// Loan engine settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LoansConfig {
    /// Whether the loan system is active.
    pub enabled: bool,
    /// Max concurrent active loans per player.
    pub max_active_per_player: usize,
    /// Minimum principal.
    pub min_amount: f64,
    /// Maximum principal.
    pub max_amount: f64,
    /// Global minimum installment amount.
    pub min_installment: f64,
    /// Raised minimum installment keyed by threshold amount string.
    pub min_installment_by_amount: BTreeMap<String, f64>,
    /// Maximum number of installments.
    pub max_installments: u32,
    /// Default hours between installments.
    pub default_interval_hours: u64,
    /// Background installment charge poll interval in seconds.
    pub charge_check_seconds: u64,
    /// Missed payments before loan becomes `DEFAULTED`.
    pub max_missed_payments: u32,
    /// Penalty effects applied while a player has a `DEFAULTED` loan.
    pub defaulted_effects: DefaultedEffectsConfig,
}

impl Default for LoansConfig {
    fn default() -> Self {
        let mut tiers = BTreeMap::new();
        tiers.insert("1000".to_owned(), 50.0);
        tiers.insert("5000".to_owned(), 250.0);
        Self {
            enabled: true,
            max_active_per_player: 1,
            min_amount: 1.0,
            max_amount: 100_000.0,
            min_installment: 1.0,
            min_installment_by_amount: tiers,
            max_installments: 60,
            default_interval_hours: 24,
            charge_check_seconds: 60,
            max_missed_payments: 3,
            defaulted_effects: DefaultedEffectsConfig::default(),
        }
    }
}

impl LoansConfig {
    /// Returns the effective minimum installment (in micro-units) for `loan_amount_micros`.
    pub fn min_installment_micros_for(&self, loan_amount_micros: i128) -> i128 {
        let mut min_val = (self.min_installment * MICRO_SCALE as f64).round() as i128;
        let mut best_threshold = i128::MIN;
        for (k, v) in &self.min_installment_by_amount {
            if let Ok(thresh_f) = k.trim().parse::<f64>()
                && thresh_f.is_finite()
            {
                let thresh_micros = (thresh_f * MICRO_SCALE as f64).round() as i128;
                if loan_amount_micros >= thresh_micros && thresh_micros >= best_threshold {
                    best_threshold = thresh_micros;
                    let tier_micros = (*v * MICRO_SCALE as f64).round() as i128;
                    if tier_micros > min_val {
                        min_val = tier_micros;
                    }
                }
            }
        }
        min_val.max(1)
    }
}

/// Penalty effects for defaulted loans.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DefaultedEffectsConfig {
    /// Whether penalty effects are applied.
    pub enabled: bool,
    /// Seconds between refreshes.
    pub refresh_seconds: u64,
    /// Duration of each applied effect in seconds.
    pub duration_seconds: u32,
    /// Effect specs formatted as `EFFECT_NAME:LEVEL` (1-based level).
    pub effects: Vec<String>,
}

impl Default for DefaultedEffectsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            refresh_seconds: 5,
            duration_seconds: 8,
            effects: vec!["SLOW:1".to_owned(), "SLOW_DIGGING:1".to_owned()],
        }
    }
}

/// Flattened message catalog loaded from `Vault/messages/messages_<lang>.yml`.
#[derive(Clone, Debug, Default)]
pub struct Messages {
    entries: BTreeMap<String, String>,
    lists: BTreeMap<String, Vec<String>>,
    /// Active language code.
    pub language: String,
}

impl Messages {
    /// Creates a catalog pre-seeded with built-in English defaults.
    pub fn builtin_en() -> Self {
        let mut m = Self {
            entries: BTreeMap::new(),
            lists: BTreeMap::new(),
            language: "en".to_owned(),
        };
        let defaults = [
            ("prefix", "&#1fc9ff&lV&#4bd7fe&la&#76e4fc&lu&#a2f2fb&ll&#cdfff9&lt"),
            ("pay.only_players", "&cOnly players can use /pay."),
            ("pay.no_permission", "&cYou do not have permission to use /pay."),
            ("pay.invalid_amount", "&cInvalid amount."),
            ("pay.player_offline", "&cPlayer &f%player% is offline; request not delivered."),
            ("pay.amount_too_small", "&cAmount must be at least &6%min%"),
            ("pay.amount_too_large", "&cAmount must be at most &6%max%"),
            ("pay.not_enough_money", "&cInsufficient funds."),
            ("pay.withdraw_failed", "&cCould not withdraw."),
            ("pay.sent_ok", "&aYou paid &6%amount% to &f%player%"),
            ("pay.received_ok", "&aYou received &6%amount% from &f%player%"),
            ("pay.cancelled", "&cPay request cancelled."),
            ("pay.menu.title_main", "&8&lSelect player"),
            ("pay.menu.title_player", "&8&lActions: &f%player%"),
            ("pay.menu.title_quick_pay", "&8&lQuick pay: &f%player%"),
            ("pay.menu.nav.prev_name", "&aPrevious page"),
            ("pay.menu.nav.next_name", "&aNext page"),
            ("pay.menu.item.pay", "&6&lPay"),
            ("pay.menu.item.loan", "&e&lLoan"),
            ("pay.menu.item.view_balance", "&e&lMoney"),
            ("pay.menu.item.charge", "&6&lCharge"),
            ("pay.menu.item.settings", "&c&lSettings"),
            ("pay.menu.item.manual_amount", "&a&lCustom amount"),
            ("pay.menu.item.back", "&c&lBack"),
            ("pay.prompt.enter_amount_pay", "&aType the amount to pay to &f%player% in chat, or &c%cancel%."),
            ("pay.prompt.enter_amount_charge", "&aType the amount you want to charge &f%player% in chat, or &c%cancel%."),
            ("pay.prompt.cancel_words", "cancel,cancelar"),
            ("pay.view.balance", "&aBalance of &f%player%: &6%amount%"),
            ("pay.request.sent", "&aRequest sent to &f%player% for &6%amount_formatted%."),
            ("pay.request.stored", "&aRequest stored; will be delivered when &f%player% joins."),
            ("pay.pending.header", "&aYou have &e%count% pending payment requests."),
            ("pay.pending.limit_notice", "&7Showing %shown% of %total%; remaining will be delivered later."),
            ("pay.error.player_not_found", "&cPlayer not found: &f%player%"),
            ("pay.error.positive_only", "&cAmount must be positive."),
            ("balance.no_permission", "&cYou do not have permission to use /balance."),
            ("balance.only_players", "&cThis command is for players only."),
            ("balance.your_balance", "&6Your balance: %amount%"),
            ("top.unknown_player", "Player"),
            ("vaultop.no_permission", "&cYou do not have permission to use /vaultop."),
            ("vaultop.top_header", "&6Top money &7(Page %page%/%pages%):"),
            ("vaultop.no_data", "&7No balance data yet."),
            ("vaultcore.menu.title", "&bVault Menu"),
            ("vaultcore.menu.item.pay", "&aPay"),
            ("vaultcore.menu.item.loan", "&aLoan"),
            ("vaultcore.menu.item.settings", "&cSettings"),
            ("vaultcore.menu.item.reload", "&eReload"),
            ("vaultcore.menu.item.update", "&bUpdate"),
            ("cmd.vault.no_permission", "&cYou do not have permission to use /vault."),
            ("plugin.reloaded", "&aConfiguration and messages reloaded (language: %lang%)."),
            ("loan.prompt.amount", "&aType the loan amount in chat, or &c%cancel%."),
            ("loan.prompt.pay_amount", "&aType how much you want to pay (or 'all'). Remaining: &e%remaining%&a. Or &c%cancel%."),
            ("loan.no_permission", "&cYou do not have permission to use loans."),
            ("loan.none", "&aYou do not have an active loan."),
            ("loan.already_active", "&cYou already have an active loan."),
            ("loan.cancelled", "&cLoan action cancelled."),
            ("loan.created", "&aLoan created: &6%amount% &7| installments: &f%installments% &7| installment: &6%installment_amount% &7| every &f%interval_hours%h"),
            ("loan.paid", "&2Your loan is fully paid."),
            ("loan.status", "&2Loan: principal &f%principal% &7| remaining &f%remaining% &7| installment &6%installment% &7| installments left &f%installments_left% &7| next charge in &c%next_in_minutes%m"),
            ("loan.menu.title", "&aLoan"),
            ("loan.menu.item.request", "&aRequest"),
            ("loan.menu.item.status", "&eStatus"),
            ("loan.menu.item.pay", "&6Pay"),
            ("loan.menu.item.settings", "&cSettings"),
            ("loan.pay.success", "&aPayment received: &6%amount%. Remaining: &e%remaining%."),
            ("loan.charge.success", "&cInstallment charged: &6%amount%. Remaining: &e%remaining%."),
            ("loan.charge.missed", "&cInstallment not charged (&6%amount%). Missed &e%missed%/%max_missed%."),
            ("loan.charge.defaulted", "&4Loan defaulted. Remaining: &e%remaining%."),
            ("loan.error.invalid_number", "&cInvalid number."),
            ("loan.error.installment_too_small", "&cFor a loan of &e%loan_amount%, the minimum installment is &e%min_installment%."),
            ("loan.error.too_small", "&cLoan amount must be at least &e%min%."),
            ("loan.error.too_large", "&cLoan amount must be at most &e%max%."),
            ("loan.error.too_many_installments", "&cToo many installments. Max: &e%max%."),
            ("loan.error.not_enough_money", "&cInsufficient funds to pay."),
            ("loan.error.deposit_failed", "&cCould not create the loan (deposit failed)."),
            ("economy.eco.usage", "&aUsage: /eco give|take|set|reset <player> [amount]"),
            ("economy.eco.no_permission", "&cYou do not have permission to use /eco."),
            ("economy.eco.player_not_found", "&cPlayer not found: &f%player%"),
            ("economy.eco.invalid_amount", "&cInvalid amount: &6%amount%"),
            ("economy.eco.positive_only", "&cAmount must be positive."),
            ("economy.eco.deposit_ok", "&aAdded &6%amount% to &f%player%."),
            ("economy.eco.withdraw_ok", "&aRemoved &6%amount% from &f%player%."),
            ("economy.eco.set_ok", "&aSet balance of &f%player% to &6%amount%."),
            ("economy.eco.reset_ok", "&aReset balance of &f%player% to &60."),
            ("economy.eco.deposit_error", "&cCould not deposit: &6%error%"),
            ("economy.eco.withdraw_error", "&cCould not withdraw: &6%error%"),
        ];
        for (k, v) in defaults {
            m.entries.insert(k.to_owned(), v.to_owned());
        }
        m
    }

    /// Overlays messages from a YAML file (nested keys flattened with `.`).
    pub fn load_yaml_file(&mut self, path: &Path, language: &str) -> Result<usize, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("failed to read messages file {}: {e}", path.display()))?;
        let doc: YamlValue = serde_yaml::from_str(&raw)
            .map_err(|e| format!("failed to parse messages file {}: {e}", path.display()))?;
        self.language = language.to_owned();
        let before = self.entries.len();
        self.flatten_yaml("", &doc);
        Ok(self.entries.len().saturating_sub(before).max(1))
    }

    fn flatten_yaml(&mut self, prefix: &str, value: &YamlValue) {
        match value {
            YamlValue::Mapping(map) => {
                for (k, v) in map {
                    if let Some(ks) = k.as_str() {
                        let key = if prefix.is_empty() {
                            ks.to_owned()
                        } else {
                            format!("{prefix}.{ks}")
                        };
                        self.flatten_yaml(&key, v);
                    }
                }
            }
            YamlValue::String(s) => {
                self.entries.insert(prefix.to_owned(), s.clone());
            }
            YamlValue::Number(n) => {
                self.entries.insert(prefix.to_owned(), n.to_string());
            }
            YamlValue::Bool(b) => {
                self.entries.insert(prefix.to_owned(), b.to_string());
            }
            YamlValue::Sequence(seq) => {
                let items: Vec<String> = seq
                    .iter()
                    .filter_map(|v| match v {
                        YamlValue::String(s) => Some(s.clone()),
                        YamlValue::Number(n) => Some(n.to_string()),
                        YamlValue::Bool(b) => Some(b.to_string()),
                        _ => None,
                    })
                    .collect();
                self.lists.insert(prefix.to_owned(), items);
            }
            _ => {}
        }
    }

    /// Raw message string for `key` (or `key` itself if missing).
    pub fn raw<'a>(&'a self, key: &'a str) -> &'a str {
        self.entries.get(key).map_or(key, String::as_str)
    }

    /// Formats a message key with `%placeholder%` replacements.
    pub fn format(&self, key: &str, vars: &[(&str, &str)]) -> String {
        let mut s = self.raw(key).to_owned();
        for (k, v) in vars {
            s = s.replace(&format!("%{k}%"), v);
        }
        s
    }

    /// Formats a message key and parses legacy `&` / `&#rrggbb` codes into a [`Text`].
    pub fn text(&self, key: &str, vars: &[(&str, &str)]) -> Text {
        let raw = self.format(key, vars);
        let opts = corelib_api::color::ColorOptions::default();
        corelib_api::color::to_text(&raw, &opts)
    }

    /// Gets a list message (e.g. lore lines).
    pub fn list(&self, key: &str, vars: &[(&str, &str)]) -> Vec<String> {
        self.lists
            .get(key)
            .map(|items| {
                items
                    .iter()
                    .map(|line| {
                        let mut s = line.clone();
                        for (k, v) in vars {
                            s = s.replace(&format!("%{k}%"), v);
                        }
                        s
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Checks whether `word` matches configured cancel words.
    pub fn is_cancel_word(&self, word: &str) -> bool {
        let trimmed = strip_legacy_codes(word).trim().to_ascii_lowercase();
        let configured = self.raw("pay.prompt.cancel_words");
        configured
            .split(',')
            .map(|w| strip_legacy_codes(w).trim().to_ascii_lowercase())
            .any(|w| !w.is_empty() && w == trimmed)
            || trimmed == "cancel"
            || trimmed == "cancelar"
    }
}

/// Loads `VaultConfig` and `Messages`, checking `Vault/config.yml` first, then
/// `plugins/vaultcore/config.toml` as fallback.
pub fn load_config_and_messages(
    data_dir: &Path,
) -> (VaultConfig, Messages, Option<PathBuf>) {
    let legacy_vault_dir = discover_vault_dir(data_dir);
    let mut cfg = VaultConfig::default();

    if let Some(ref vdir) = legacy_vault_dir {
        let yml = vdir.join("config.yml");
        if yml.is_file()
            && let Ok(raw) = fs::read_to_string(&yml)
            && let Ok(parsed) = serde_yaml::from_str::<VaultConfig>(&raw)
        {
            cfg = parsed;
        }
    } else {
        let toml_path = data_dir.join("config.toml");
        if toml_path.is_file()
            && let Ok(raw) = fs::read_to_string(&toml_path)
            && let Ok(parsed) = toml::from_str::<VaultConfig>(&raw)
        {
            cfg = parsed;
        }
    }

    let resolved_vault_dir = cfg
        .vault_dir
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or(legacy_vault_dir);

    let mut messages = Messages::builtin_en();
    if let Some(ref vdir) = resolved_vault_dir {
        let lang = cfg.language.trim();
        let lang_file = vdir.join("messages").join(format!("messages_{lang}.yml"));
        let fallback_en = vdir.join("messages").join("messages_en.yml");
        if fallback_en.is_file() {
            let _ = messages.load_yaml_file(&fallback_en, "en");
        }
        if lang != "en" && lang_file.is_file() {
            let _ = messages.load_yaml_file(&lang_file, lang);
        }
    }

    (cfg, messages, resolved_vault_dir)
}

/// Discovers the sibling `plugins/Vault` directory relative to `plugins/vaultcore`.
pub fn discover_vault_dir(data_dir: &Path) -> Option<PathBuf> {
    let parent = data_dir.parent()?;
    let candidate = parent.join("Vault");
    if candidate.is_dir() {
        return Some(candidate);
    }
    let cwd_candidate = PathBuf::from("plugins").join("Vault");
    if cwd_candidate.is_dir() {
        return Some(cwd_candidate);
    }
    None
}

/// Strips legacy `&` and `§` formatting codes (including `&#rrggbb`).
pub fn strip_legacy_codes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if (c == '&' || c == '§') && chars.peek().is_some()
            && let Some(&next) = chars.peek() {
                if next == '#' {
                    chars.next();
                    for _ in 0..6 {
                        if let Some(&h) = chars.peek()
                            && h.is_ascii_hexdigit()
                        {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    continue;
                }
                if "0123456789abcdefklmnorxABCDEFKLMNORX".contains(next) {
                    chars.next();
                    continue;
                }
            }
        out.push(c);
    }
    out
}

/// Formats micro-units (`10^-4`) as a raw decimal string without trailing zeros.
pub fn format_raw_micros(micros: i128) -> String {
    let neg = micros < 0;
    let abs = micros.unsigned_abs();
    let whole = abs / (MICRO_SCALE as u128);
    let frac = abs % (MICRO_SCALE as u128);
    let sign = if neg { "-" } else { "" };
    if frac == 0 {
        format!("{sign}{whole}")
    } else {
        let mut frac_str = format!("{frac:04}");
        while frac_str.ends_with('0') {
            frac_str.pop();
        }
        format!("{sign}{whole}.{frac_str}")
    }
}

/// Formats micro-units (`10^-4`) with exact `dp` decimal places (`0..=8`).
pub fn format_fixed_micros(micros: i128, dp: usize) -> String {
    let dp = dp.min(8);
    let neg = micros < 0;
    let abs = micros.unsigned_abs();
    let whole = abs / (MICRO_SCALE as u128);
    let frac = abs % (MICRO_SCALE as u128);
    let sign = if neg { "-" } else { "" };
    if dp == 0 {
        let rounded = if frac >= (MICRO_SCALE as u128) / 2 {
            whole + 1
        } else {
            whole
        };
        return format!("{sign}{rounded}");
    }
    if dp <= 4 {
        let drop_pow = 10u128.pow((4 - dp) as u32);
        let scaled = frac / drop_pow;
        let rem = frac % drop_pow;
        let mut scaled = if drop_pow > 1 && rem >= drop_pow / 2 {
            scaled + 1
        } else {
            scaled
        };
        let mut whole = whole;
        let limit = 10u128.pow(dp as u32);
        if scaled >= limit {
            scaled -= limit;
            whole += 1;
        }
        format!("{sign}{whole}.{scaled:0width$}", width = dp)
    } else {
        let pad_zeros = dp - 4;
        let mut frac_str = format!("{frac:04}");
        for _ in 0..pad_zeros {
            frac_str.push('0');
        }
        format!("{sign}{whole}.{frac_str}")
    }
}

/// Formats micro-units with comma thousands separators and `dp` decimal places.
pub fn format_commas_micros(micros: i128, dp: usize) -> String {
    let fixed = format_fixed_micros(micros, dp);
    let (sign, rest) = if let Some(stripped) = fixed.strip_prefix('-') {
        ("-", stripped)
    } else {
        ("", fixed.as_str())
    };
    let (int_part, frac_part) = match rest.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (rest, None),
    };
    let mut with_commas = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (idx, ch) in int_part.chars().enumerate() {
        if idx > 0 && (int_part.len() - idx).is_multiple_of(3) {
            with_commas.push(',');
        }
        with_commas.push(ch);
    }
    match frac_part {
        Some(f) => format!("{sign}{with_commas}.{f}"),
        None => format!("{sign}{with_commas}"),
    }
}

/// Formats micro-units in abbreviated short notation (`1.2k`, `3.4m`, `5.6b`, `7.8t`).
pub fn format_short_micros(micros: i128, abbr: &AbbreviateConfig) -> String {
    let val = (micros as f64) / (MICRO_SCALE as f64);
    let abs = val.abs();
    let dp = abbr.decimals.min(4);
    let (div, suf) = if abs >= 1_000_000_000_000.0 {
        (1_000_000_000_000.0, abbr.suffix.t.as_str())
    } else if abs >= 1_000_000_000.0 {
        (1_000_000_000.0, abbr.suffix.b.as_str())
    } else if abs >= 1_000_000.0 {
        (1_000_000.0, abbr.suffix.m.as_str())
    } else if abs >= 1_000.0 {
        (1_000.0, abbr.suffix.k.as_str())
    } else {
        return format_raw_micros(micros);
    };
    let scaled = val / div;
    let mut num = format!("{scaled:.dp$}");
    if num.contains('.') {
        while num.ends_with('0') {
            num.pop();
        }
        if num.ends_with('.') {
            num.pop();
        }
    }
    format!("{num}{suf}")
}

/// Formats micro-units according to `CurrencyConfig`.
pub fn format_currency_micros(micros: i128, cfg: &CurrencyConfig) -> String {
    let number = if cfg.abbreviate.enabled {
        format_short_micros(micros, &cfg.abbreviate)
    } else {
        match cfg.format.to_ascii_lowercase().as_str() {
            "fixed" => format_fixed_micros(micros, 2),
            "commas" => format_commas_micros(micros, 2),
            _ => {
                if micros % MICRO_SCALE == 0 {
                    format_commas_micros(micros, 0)
                } else {
                    format_commas_micros(micros, 2)
                }
            }
        }
    };
    let sep = if cfg.space { " " } else { "" };
    if cfg.position.eq_ignore_ascii_case("prefix") {
        format!("{}{sep}{number}", cfg.symbol)
    } else {
        format!("{number}{sep}{}", cfg.symbol)
    }
}
