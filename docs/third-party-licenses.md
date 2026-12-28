# ContactPilot 第三方依赖许可证清单（自动生成）

生成方式：`cargo metadata --format-version 1 --offline` 对 `Cargo.lock` 解析后的全量依赖（含传递依赖）统计；`contactpilot` 自身许可为 Apache-2.0（见根目录 LICENSE）。

- 依赖包总数（按 name+version 去重）：**370**
- 许可证分布：
  - MIT / Apache-2.0 / BSD / Zlib / ISC 等宽松许可: 341
  - Unicode-3.0: 20
  - Unlicense: 6
  - CC0: 2
  - CDLA-Permissive-2.0: 1

说明：`Unicode-3.0` 来自 ICU4X/IDNA 相关 crate（宽松）；`CDLA-Permissive-2.0` 来自 `webpki-roots`（宽松）；`r-efi` 为 `MIT OR Apache-2.0 OR LGPL-2.1-or-later` 三选一，可按 MIT/Apache-2.0 使用；全部依赖中没有 AGPL / GPL-only / MPL 项目。

## 直接依赖

| crate | 版本 | 许可证 |
| --- | --- | --- |
| anyhow | 1.0.105 | MIT OR Apache-2.0 |
| base64 | 0.22.1 | MIT OR Apache-2.0 |
| base64 | 0.23.1 | MIT OR Apache-2.0 |
| chrono | 0.4.46 | MIT OR Apache-2.0 |
| clap | 4.6.10 | MIT OR Apache-2.0 |
| fontdue | 0.9.5 | MIT OR Apache-2.0 OR Zlib |
| image | 0.25.10 | MIT OR Apache-2.0 |
| rapidocr-core | 0.3.1 | Apache-2.0 |
| regex | 1.13.2 | MIT OR Apache-2.0 |
| reqwest | 0.12.28 | MIT OR Apache-2.0 |
| rmcp | 3.17.0 | Apache-2.0 |
| roxmltree | 0.20.0 | MIT OR Apache-2.0 |
| rusqlite | 0.44.0 | MIT |
| serde | 1.0.230 | MIT OR Apache-2.0 |
| serde_json | 1.0.157 | MIT OR Apache-2.0 |
| thiserror | 2.0.24 | MIT OR Apache-2.0 |
| tokio | 1.55.0 | MIT |
| uuid | 1.30.0 | Apache-2.0 OR MIT |

（同名 crate 若有多个传递版本会一并列出，如 `base64` 0.22 为直接依赖、0.23 为 rmcp 传递依赖。）

## 强 copyleft / 未知许可证依赖

无。

## 运行时外部组件

| 组件 | 版本 | 许可证 | 获取方式 |
| --- | --- | --- | --- |
| ONNX Runtime（静态库，经 ort-sys） | 1.31.0 | MIT | cdn.pyke.io 预编译归档，sha256 校验后放入 ORT 缓存目录 |
| PP-OCRv6 small 模型（rapidocr-core 模型集 ppocrv6-small） | ppocrv6-small | Apache-2.0 | 运行时下载到 CONTACTPILOT_MODELS_DIR |
| SQLite（bundled 进 libsqlite3-sys，经 rusqlite） | 随 crate 内置 | Public Domain | 随 crate 编译 |

## 未进入依赖的评估对象

AGPL-3.0（ultralytics、Skyvern）、无 LICENSE（pure-onnx-ocr、wxauto4）的项目均未进入依赖树；详见 docs/open-source-research.md。
