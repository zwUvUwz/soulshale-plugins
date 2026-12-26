# Plugin Internationalization (i18n) Guide / Hướng dẫn đa ngôn ngữ cho Plugin

> Uses the shared `abi_support::i18n::I18n` helper — **zero external dependencies**, hot-reloadable without recompiling, automatic fallback to `en.yml`.
>
> *Dùng chung helper `abi_support::i18n::I18n` — **0 dependency ngoài**, hot-reload không cần build lại, tự fallback về `en.yml`.*

---

## 1. Directory Layout / Cấu trúc thư mục

```text
plugins/<plugin-name>/
├── plugin.toml
├── <plugin_lib>.{dll,so,dylib}
├── config.yml          # locale: "en" | "vi" | "ja" | ...
└── lang/
    ├── en.yml          # default fallback (required / bắt buộc)
    ├── vi.yml          # Vietnamese translation (bản dịch tiếng Việt)
    └── ja.yml          # community/admin translations (no Rust rebuild needed)
```

## 2. Usage in Rust / Cách dùng trong Rust

```rust
use abi_support::i18n::I18n;
use std::sync::Arc;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

// Inside load():
let i18n = Arc::new(I18n::load(&data_dir, &cfg.locale, &[("en", EN_YML), ("vi", VI_YML)]));

// When sending a message:
let msg = i18n.get("errors.no_perm", &[("cmd", "/demo")]);

// On /<cmd> reload:
i18n.reload();
```

## 3. YAML Key Rules / Quy tắc viết key YAML

- **EN:** Both nested and flat keys work (`errors.no_perm` == `errors:\n  no_perm: "..."`). Use consistent placeholders: `{player}`, `{amount}`, `{cmd}`, `{time}`. Lookup order is `active locale` -> `en.yml` -> raw `key` (never panics). Newly added embedded keys work automatically even when an admin keeps an older `en.yml` on disk.
- **VI:** Hỗ trợ cả key phẳng lẫn lồng nhau. Placeholder thống nhất dạng `{player}`, `{amount}`, `{cmd}`, `{time}`. Thứ tự tra cứu: `active locale` -> `en.yml` -> trả chính `key` (không bao giờ panic). Key mới trong bản Rust mới vẫn tự hoạt động kể cả khi admin giữ `en.yml` cũ trên đĩa.
