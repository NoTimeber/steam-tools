# Steam 工具台(桌面版)

用 Rust 和 [CPUI](https://github.com/DEEIX-AI/cpui) 重写的 Steam 工具台,Windows 本地运行的单个 exe,不带 Node 和浏览器内核。功能从网页版 `steam-tools` 逐步迁移。

| 目录 | 内容 |
|---|---|
| `crates/app` | 界面和程序入口 |
| `crates/steam` | Steam 连接、CS2 / TF2 的 GC 消息、库存和市场 |
| `crates/uu` | 悠悠有品的接口:待发货、报价、上架改价、短信登录 |

```powershell
cargo test --workspace      # 测试
cargo build --release       # 生成 target/release/steam-tools.exe
cargo run -p steam --example probe   # 匿名连一次 Steam
```

编译需要 Rust 和 Visual Studio 生成工具(C++)。

`crates/steam/tests/vectors.json` 是用网页版依赖的 GC 库编码的假数据,用来核对 Rust 这边编码、解码是否一致;重新生成:

```powershell
node crates/steam/tests/gen-vectors.cjs ../steam-tools crates/steam/tests/vectors.json
```

`crates/steam/data/market-names.tsv.gz` 是搜商品用的词库(英文名、中文名、市场编号),从网页版带的数据生成。中文名来自 [ByMykel/CSGO-API](https://github.com/ByMykel/CSGO-API)(MIT,见同目录的 `LICENSE-CSGO-API`),市场编号来自 [somespecialone/steam-market-ids](https://github.com/somespecialone/steam-market-ids)(WTFPL)。重新生成:

```powershell
node crates/steam/data/gen-market-names.mjs ../steam-tools crates/steam/data/market-names.tsv.gz
```
