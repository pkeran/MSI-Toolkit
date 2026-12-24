# Third-Party Open-Source Notices

MSI-Toolkit incorporates ideas and clean-room Rust ports of algorithms from the following open-source projects:

1. **UserChoiceLatestHash** (`https://github.com/cssxn/UserChoiceLatestHash`)
   - License: MIT License
   - Usage: Windows 11 24H2/25H2/26H2 `UserChoiceLatest` (`7D60`) canonical input builder, lookup tables, and hash codec ported to native Rust in `crates/msilt-hal/src/file_assoc/hash_latest.rs` and `hash_latest_tables.rs`.

2. **SFTA / PS-SFTA** (`https://github.com/DanysysTeam/SFTA`, `https://github.com/DanysysTeam/PS-SFTA`)
   - License: MIT License
   - Usage: Classic Windows 10/11 `UserChoice` MD5 + 64-bit mixer hash algorithm ported to native Rust in `crates/msilt-hal/src/file_assoc/hash_classic.rs`.

3. **pineapple-assoc-manager** (`https://github.com/BLumia/pineapple-assoc-manager`) & **File Default Master (`default-app`)** (`https://github.com/qianli-wang/default-app`)
   - Licenses: MIT License / Apache-2.0 License
   - Usage: Design patterns for per-user custom portable `.exe` ProgId registration, category batch association, and snapshot backup/restore.

4. **Microsoft Fluent System Icons** (`https://github.com/microsoft/fluentui-system-icons`)
   - License: MIT License
   - Usage: SVG UI icon assets under `crates/msilt-ui/ui/assets/icons/`.
