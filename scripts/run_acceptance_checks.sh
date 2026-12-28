#!/usr/bin/env bash
# ContactPilot acceptance checks — maps the 10 acceptance items of the task
# brief to real commands / tests and records honest status labels:
#   PASS(real)        real component executed in this environment
#   PASS(simulated)   wechat_sim test double (NOT real WeChat)
#   PASS(synthetic)   synthetic page + real OCR (NOT a real WeChat screenshot)
#   PASS(mock)        mock_windows_mcp over real MCP stdio (NOT real Windows)
#   BLOCKED           needs hardware/software not available here (Windows / real phone / real WeChat)
#
# Usage: bash scripts/run_acceptance_checks.sh [report.md]
set -u
cd "$(dirname "$0")/.."
ROOT="$PWD"
export PATH="$HOME/.cargo/bin:$PATH"

REPORT="${1:-$ROOT/docs/acceptance-report.md}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/contactpilot_acceptance.XXXXXX")"
LOG="$WORK/logs"
mkdir -p "$LOG"

echo "== ContactPilot acceptance checks =="
echo "root: $ROOT"
echo "work: $WORK"

echo "-- building binaries/tests (debug) --"
if ! cargo test --no-run --no-default-features --tests >"$LOG/build_nofeat.log" 2>&1; then
  echo "build (--no-default-features) FAILED — see $LOG/build_nofeat.log"; tail -20 "$LOG/build_nofeat.log"; exit 1
fi
if ! cargo test --no-run --tests >"$LOG/build_default.log" 2>&1; then
  echo "build (default, with ocr feature) FAILED — see $LOG/build_default.log"; tail -30 "$LOG/build_default.log"; exit 1
fi
BIN="$ROOT/target/debug/contactpilot"
MOCK="$ROOT/target/debug/mock_windows_mcp"

declare -a LINES=()
record() { # id | name | status | evidence
  LINES+=("$1|$2|$3|$4")
  echo "[$3] $1 $2 — $4"
}

run_test() { # test-name, logfile ; returns 0 on success
  cargo test --test "$1" -- --test-threads=1 >"$LOG/$2" 2>&1
}

# --- Test 1: connect desktop, recognise target app window -------------------
if cargo test --test mcp_client_test -- --test-threads=1 >"$LOG/mcp.log" 2>&1; then
  record "T1" "连接电脑并识别目标窗口" "PASS(mock)" "rmcp stdio 客户端驱动 mock_windows_mcp：10 个工具、Snapshot 返回微信窗口元素树、Screenshot 返回真实 PNG 文件；真实 Windows-MCP/桌面未运行（无 Windows）"
else
  record "T1" "连接电脑并识别目标窗口" "FAIL" "mcp_client_test 失败：$LOG/mcp.log"
fi

# --- Test 2: OCR reads contact page (synthetic page + real RapidOCR) --------
if CONTACTPILOT_TEST_MODELS_DIR="$ROOT/models" cargo test --test ocr_rapidocr_test -- --test-threads=1 --nocapture >"$LOG/ocr.log" 2>&1; then
  OCR_SUMMARY="$(grep -c 'DETAIL OCR\|LIST OCR' "$LOG/ocr.log" || true)"
  record "T2" "视觉识别与 OCR 读取联系人页面" "PASS(synthetic)" "RapidOCR(rapidocr-core 0.3.1, ppocrv6-small, ONNX Runtime CPU) 真实识别 synth.rs 合成联系人详情/列表页并抽取字段；合成页面非真实微信截图"
else
  record "T2" "视觉识别与 OCR 读取联系人页面" "FAIL" "ocr_rapidocr_test 失败：$LOG/ocr.log"
fi

# --- Test 3: extract contact basic fields -----------------------------------
if cargo test --test foundations_test -- --test-threads=1 >"$LOG/foundations.log" 2>&1; then
  record "T3" "提取联系人基础信息" "PASS(real)" "字段抽取单测（标签/分段/手机号归一化/备注）+ 真实 OCR 文本抽取；字段带来源与置信度"
else
  record "T3" "提取联系人基础信息" "FAIL" "foundations_test 失败：$LOG/foundations.log"
fi

# --- Test 4: AI classify + remark suggestion --------------------------------
if cargo test --test llm_planner_test -- --test-threads=1 >"$LOG/llm.log" 2>&1; then
  LLM_NOTE="规则规划器/标签建议/备注建议实测；OpenAI 兼容 LLM 回退用本地假 HTTP 服务验证契约与容错；未连真实云端模型"
  record "T4" "AI 分类并生成备注建议" "PASS(rule+llm-contract)" "$LLM_NOTE"
else
  record "T4" "AI 分类并生成备注建议" "FAIL" "llm_planner_test 失败：$LOG/llm.log"
fi

# --- Test 5/6/7/8: batch tag / preview+execute / read-back / retry+audit ----
if cargo test --test simulated_engine_test -- --test-threads=1 >"$LOG/engine.log" 2>&1; then
  record "T5" "对一批测试联系人生成标签方案" "PASS(simulated)" "wechat_sim 测试替身 8 个演示联系人：batch_tag 预览 pending/skip；quoted 新标签「待激活」；人工 accept_tag"
  record "T6" "预览批量修改任务，用户确认后执行" "PASS(simulated)" "submit→Previewed（pending=4 skip=4）→审批前 execute 被拒→approve→execute（succeeded=4 verified=4）；真实微信未验证"
  record "T7" "重新读取界面验证修改结果" "PASS(simulated)" "execute 后 read_remark/read_permission 回读比对并写 remark_history(status=applied)+audit；wechat_sim 状态文件实际变更"
  record "T8" "失败重试、任务中断、日志记录" "PASS(simulated)" "注入 5 次瞬时失败 + max_retries=2：首次 PartiallyCompleted(failed=1,attempts=3)→retry_failed→Completed；reject 流程不可执行；audit 全记录"
else
  for id in T5 T6 T7 T8; do record "$id" "批量任务引擎" "FAIL" "simulated_engine_test 失败：$LOG/engine.log"; done
fi

# --- Test 9: permission capability reality ----------------------------------
if cargo test --test wechat_desktop_test -- --test-threads=1 >"$LOG/desktop.log" 2>&1 && cargo test --test wechat_android_test -- --test-threads=1 >"$LOG/android.log" 2>&1; then
  record "T9" "验证权限设置的真实支持情况" "BLOCKED(real) / PASS(gate)" "真实适配器 probe→Unknown，权限预览全部 blocked、写操作返回 UnverifiedCapability；仅 wechat_sim 测试替身放行。真实微信客户端能力未验证（本环境无 Windows/真机）"
else
  record "T9" "验证权限设置的真实支持情况" "FAIL" "wechat_desktop_test / wechat_android_test 失败：$LOG/desktop.log / $LOG/android.log"
fi

# --- Test 10: backup / restore / privacy ------------------------------------
if cargo test --test storage_test -- --test-threads=1 >"$LOG/storage.log" 2>&1 && run_test cli_test cli.log; then
  record "T10" "数据备份、恢复和隐私保护" "PASS(real)" "SQLite backup/restore、JSON export/import、CLI backup/restore/export/import 实测；.gitignore 排除数据库/截图/密钥；本地优先"
else
  record "T10" "数据备份、恢复和隐私保护" "FAIL" "storage_test/cli_test 失败：$LOG/storage.log $LOG/cli.log"
fi

# --- Extra: CLI end-to-end demo on wechat_sim (evidence of runnable binary) --
DEMO_DIR="$WORK/demo"
mkdir -p "$DEMO_DIR"
if CONTACTPILOT_DB_PATH="$DEMO_DIR/cp.db" CONTACTPILOT_ADAPTER=sim CONTACTPILOT_SIM_STATE="$DEMO_DIR/sim.json" \
   CONTACTPILOT_OCR_ENGINE=none "$BIN" sync >/dev/null 2>&1 && \
   CONTACTPILOT_DB_PATH="$DEMO_DIR/cp.db" CONTACTPILOT_ADAPTER=sim CONTACTPILOT_SIM_STATE="$DEMO_DIR/sim.json" \
   CONTACTPILOT_OCR_ENGINE=none "$BIN" run "按统一规则修改备注" --yes --by acceptance >"$LOG/cli_demo.log" 2>&1; then
  record "X1" "CLI 端到端（wechat_sim）" "PASS(simulated)" "$(grep -m1 '执行报告' "$LOG/cli_demo.log" | sed 's/^[[:space:]]*//')"
else
  record "X1" "CLI 端到端（wechat_sim）" "FAIL" "见 $LOG/cli_demo.log"
fi

# --- Write markdown report ---------------------------------------------------
{
  echo "# ContactPilot 验收检查报告（自动生成）"
  echo
  echo "- 生成时间（UTC）：$(date -u '+%Y-%m-%d %H:%M:%S')"
  echo "- 主机：$(uname -srm)"
  echo "- Rust：$(rustc --version 2>/dev/null || echo 'n/a')"
  echo "- 命令：\`bash scripts/run_acceptance_checks.sh\`"
  echo
  echo "状态含义：PASS(real)=真实组件实测；PASS(simulated)=wechat_sim 测试替身（非真实微信）；PASS(synthetic)=合成页面+真实 OCR（非真实微信截图）；PASS(mock)=mock_windows_mcp 走真实 MCP stdio（非真实 Windows）；BLOCKED=本环境缺硬件/软件，未验证。"
  echo
  echo "| 编号 | 验收项 | 状态 | 证据 / 说明 |"
  echo "| --- | --- | --- | --- |"
  for line in "${LINES[@]}"; do
    IFS='|' read -r id name status ev <<<"$line"
    echo "| $id | $name | $status | ${ev//|/\\|} |"
  done
  echo
  echo "未验证 / 阻塞项：真实 Windows 微信桌面端连接与写入（需 Windows + CursorTouch/Windows-MCP + 真实微信）、真实 Android 真机、真实微信上六种好友权限的支持情况、真实云端 LLM 厂商联调、iOS。"
  echo
  echo "日志目录（临时）：\`$LOG\`"
} >"$REPORT"
echo "report written: $REPORT"