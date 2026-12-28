# 贡献指南（Contributing）

感谢愿意改进 ContactPilot！请先阅读本指南与 [docs/architecture.md](docs/architecture.md)、[docs/security.md](docs/security.md)。

## 开发环境

```bash
git clone https://github.com/balongtan888/ContactPilot.git
cd ContactPilot
rustup show                        # 需要 Rust >= 1.92
cargo test --no-fail-fast          # 首次含 OCR 测试会下载 ppocrv6-small 模型到 ./models
cargo test --no-default-features   # 不链接 ONNX Runtime 的快速子集
```

- 默认特性 `ocr` 会静态链接 ONNX Runtime 1.31.0（ort-sys 自动下载；若 TLS 失败见 docs/compatibility.md §1）。
- 代码格式化：`cargo fmt`；静态检查：`cargo clippy --all-targets`。

## 不可破坏的红线（Invariants）

1. **事实与推测分离**：只有 `Ocr/Uia/User/Platform` 来源可以 `verified=true`；LLM/规则只能写入 `candidates`。不要绕过 `ContactField::observed()` / `inferred()`。
2. **变更必须预览 + 人工确认 + 回读验证**：`execute` 只能接受 `Approved` 任务；执行后必须 `read_remark`/`read_permission` 回读一致才算 `verified`。
3. **未验证能力不得伪造成功**：没有在真实客户端/真机验证过的写入必须返回 `UnverifiedCapability` 或 `NotImplemented`，并保留 `guard()`。
4. **权限门禁**：`PermissionManager::ensure_allowed` 只放行 `Supported` 且带 `verified_at` 的能力；不要给真实适配器把 `probe_permission` 改成 `Supported`，除非有真实客户端验证证据。
5. **真实 / 替身 / 合成必须标注**：`wechat_sim`、`mock_windows_mcp`、`synth.rs` 的输出要保留“测试替身/模拟/合成，非真实微信”的说明。
6. **不引入 AGPL / 无 LICENSE 依赖**；新依赖需更新 `docs/third-party-licenses.md`（`cargo metadata` 重新生成）和 `docs/open-source-research.md`。
7. **本地优先隐私**：不提交 `*.db`、`contactpilot.sim.json`、`models/`、截图、`.env`。

## 提交改动

1. Fork 并从 `main` 建分支：`feat/xxx`、`fix/xxx`、`docs/xxx`。
2. 新增行为请同时新增/更新测试（`tests/` 集成测试或模块内 `#[cfg(test)]`）。
3. 涉及真实平台适配器时，在 PR 描述中贴出：操作系统版本、微信版本、硬件/设备、复现命令、真实截图（脱敏）与前后输出；没有真机证据请保持 guarded 并在文档标注“未验证”。
4. 确保 `cargo test --no-fail-fast` 全部通过（或明确说明哪些测试因缺少硬件/网络被跳过）。
5. 更新 `CHANGELOG.md`（Unreleased 段落）与相关文档。

## Commit 信息

使用简洁的祈使句，例如：

- `feat(engine): add retry_failed for failed preview items`
- `fix(ocr): fall back to ModelsMissing when allow_download is false`
- `docs(compatibility): record real-device validation status`

## 报告问题

- Bug / 功能建议：GitHub Issues（附版本 `contactpilot --version`、OS、复现步骤、日志）。
- 安全问题：不要公开开 Issue，见 [SECURITY.md](SECURITY.md)。

## 许可证

提交贡献即表示你同意以 [MIT + NO CLAUDE License（MITNC-1.0）](LICENSE) 许可证发布你的贡献（源码可用协议，排除 Anthropic / Claude 及相关主体）。