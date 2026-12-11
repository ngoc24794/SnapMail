<div align="center">

<img src="crates/snapmail-app/assets/snapmail-icon-256.png" alt="SnapMail Logo" width="96" height="96" />

# SnapMail

**An ultra-lightweight, local-first desktop email client written in 100% Pure Rust.**  
Zero WebView. Zero Electron. Zero Tauri. Single ~15 MB native executable.

[![Rust](https://img.shields.io/badge/Rust-Stable-orange?logo=rust)](https://www.rust-lang.org/)
[![UI](https://img.shields.io/badge/UI-cpui%200.2.0-4F46E5)](https://crates.io/crates/cpui)
[![Storage](https://img.shields.io/badge/Storage-SQLite%20WAL%20%2B%20FTS5-059669)](https://www.sqlite.org/)

</div>

---

## Preview

<p align="center">
  <img src="docs/screenshots/snapmail-workspace.png" alt="SnapMail 3-Pane Desktop Workspace" width="100%" />
</p>

---

## Why SnapMail?

Modern desktop email clients often bundle an entire Chromium browser runtime, consuming hundreds of megabytes of RAM just to read plain text and HTML emails. **SnapMail** takes a local-first, native-first approach:

- **100% Pure Rust UI (`cpui 0.2.0`):** CPU-rendered immediate-mode interface with instant switching (64-entry LRU cache + background prefetch), Light & Dark themes, and English / Vietnamese localization.
- **Local-First & Read-Only POP3 Safety:** Messages are stored locally in SQLite (WAL + FTS5 full-text search) with deduplicated SHA-256 `.eml` blobs. SnapMail **strictly never sends `DELE`** to your POP3 server.
- **Protocol-Agnostic Architecture:** Built around an async `IncomingProvider` trait with POP3/POP3S/STLS and ESMTP/SMTPS/STARTTLS implemented first (including optional Windows SChannel `legacy-tls` fallback for older corporate mail servers like MDaemon).

---

## Key Features

- **Account Setup, Signatures & Secure Credentials**
  - Built-in **Settings → Accounts** modal for POP3 & SMTP configuration (`POP3S`, `STLS`, `SMTPS`, `STARTTLS`, `Legacy TLS`, and opt-in self-signed TLS certificates) with **Port ↔ TLS Auto-Switch** (`110`/`587`/`25` ↔ `STARTTLS`, `995`/`465` ↔ `Implicit TLS`).
  - Live **Test Connection** for both POP3 and SMTP.
  - Passwords stored securely in the OS credential store (**Windows Credential Manager** via `keyring`), never in SQLite.
  - **Settings → Signatures**: Configure reusable **Plain Text** or **Rich 2-Column + Logo Image** corporate signatures per account with a live preview, default selection, and automatic `cid:` inline MIME embedding on new emails and replies/forwards.
- **Contacts / Address Book**
  - Local SQLite address book with search, favorites, usage-frequency ranking, full CRUD, and 1-click **Import from Mail** auto-harvesting (plus automatic contact tracking when sending/syncing).
- **Folders, Labels & Local Mail Actions**
  - System folders (`Inbox`, `Starred`, `Sent`, `Drafts`, `Archive`, `Trash`), user-defined custom folders, and color-coded multi-labels.
  - Full local organization: Mark Read/Unread, Star, Move to Folder, Assign Labels, Archive, Move to Trash, and Empty Trash.
- **Gmail-Style Incoming Mail Rules Engine**
  - Configure prioritized rules (`Match ALL` Gmail default or `Match ANY`) with **From**, **To / Cc**, **Subject**, **Has the words**, **Doesn't have**, **Larger/Smaller than (KB)**, and **Has attachment** criteria.
  - Automatic actions (`Skip Inbox / Archive`, `Mark as read`, `Star`, `Move to folder`, `Apply labels`, `Move to Trash`, `Stop processing`), **Live Match Preview** (matching count + sample emails), **Apply to matching emails** on Save, **"Run on Inbox"**, and 1-click **"Create Rule"** from any email.
- **Upgraded Compose, Inline Reply & Two-Way Attachments**
  - Standalone **New Message** modal (`+ Compose` / `Ctrl+N`) with toggleable **Cc / Bcc** fields, live **contact autocomplete**, an inline **contact picker**, a **Signature selector**, and `Ctrl+Enter` send shortcut, alongside the docked **Inline Reply / Reply All / Forward** composer with draft auto-save.
  - Outgoing emails are saved locally as `.eml` blobs in `Sent` and linked into **JWZ conversation threads** via RFC 5322 headers (`Message-ID`, `In-Reply-To`, `References`).
  - Native OS file pickers (`rfd`) for attaching files when composing and opening/saving received attachments.
- **Rich Native Email Rendering**
  - Full Vietnamese & English UTF-8 MIME decoding, bounded rich text wrapping, clickable links, native tables, inline `cid:` images (including in-place borderless 2-column corporate signatures), collapsible quoted history (`[•••]`), and sanitized **Open HTML in Browser** fallback.

---

## Workspace Architecture

```text
SnapMail/
├── crates/
│   ├── snapmail-core/      # Domain models, traits, events, and CUID2 identifiers
│   ├── snapmail-pop3/      # Async POP3S / STLS client (read-only; DELE forbidden)
│   ├── snapmail-smtp/      # Async SMTPS / STARTTLS client + RFC 5322 MIME builder
│   ├── snapmail-mime/      # MIME parser, HTML-to-RichBlock converter, attachment extractor
│   ├── snapmail-storage/   # SQLite WAL + FTS5 store, SHA-256 .eml blobs, Mail Rules engine
│   └── snapmail-app/       # Pure-Rust cpui desktop application & Tokio background worker
└── docs/
    └── screenshots/        # Application screenshots
```

---

## Getting Started

### Prerequisites
- [Rust](https://rustup.rs/) (stable toolchain)
- Windows 10/11 (primary target; builds cleanly with `cargo`)

### Build & Run
```bash
# Run all workspace tests
cargo test --workspace

# Build optimized release binary
cargo build --release -p snapmail-app

# Launch SnapMail
./target/release/snapmail-app.exe
```

> **Tip:** To isolate local data in a custom folder (e.g., for testing), set the `SNAPMAIL_DATA_DIR` environment variable before launching.

### Pure-Rust TLS Build (without `legacy-tls`)
```bash
cargo test -p snapmail-pop3 --no-default-features
cargo test -p snapmail-smtp --no-default-features
```

---

## License

This project is currently proprietary / internal PoC & MVP software.
