# unipus-pilot

U校园 course-v2 自动作答引擎。Rust 单二进制，共享一套 `Engine::dispatch`，同时提供行式 JSONL、MCP stdio 与本机 HTTP API。

v0.1 支持 **course-v2**。课程列表只显示 V2 资源；V3 课程在后续版本适配。

## 能力

- 账号登录、Cookie 导入、多会话隔离（Cookie、UA/客户端提示、限流、运行状态）
- course-v2 课程/教材枚举
- 教材全景：完成度、成绩、总时长、单元/小节时长与状态（`open` / `expired` / `not_started` / `locked`）
- 答案拉取与解密，按题型组装、校验、提交
- course-v2 优先题库答案；缺答案的主观/讨论题才调用 AI
- 学习时长上报请求与读回、会话级后台心跳保活；上报增量仍需平台读数确认
- 整本、单元、小节或指定任务范围执行；`dry_run` 预演

## 约束

- 提交频率按 U校园限制节流；提交、发帖、上传失败后留待下次运行重试。
- 题干/附件会发送到你配置的 OpenAI 兼容服务；默认 OpenRouter `openrouter/free`。
- AI 密钥缺失时，需要 AI 的任务跳过并记录原因，流程继续。

## 快速开始

```bash
cargo build --locked
cp config.example.toml config.toml
# 填账号，或 export UNIPUS_USERNAME / UNIPUS_PASSWORD
target/debug/unipus-pilot login
target/debug/unipus-pilot courses
target/debug/unipus-pilot auto --dry-run   # 预演：抓题算答案，显示预计停留，跳过提交
target/debug/unipus-pilot auto             # 实际完成
# 结课教材加 --redo --include-expired 重做旧任务
target/debug/unipus-pilot http --port 8765  # 需 UNIPUS_HTTP_TOKEN
```

口语任务优先调用本机 `edge-tts`；macOS 可回退到 `say`，格式转换使用 `ffmpeg`。

MCP：

```json
{"mcpServers":{"unipus-pilot":{"command":"/abs/path/unipus-pilot","args":["mcp"]}}}
```

JSONL：

```bash
printf '%s\n' '{"tool":"list_courses"}' | target/debug/unipus-pilot api
```

所有会话相关工具接受可选 `session_id`，默认 `default`。Cookie 文件按会话派生（`cookies-<session>.json`）。

## 主要工具

`login` `logout` `import_cookies` `session_list` `session_status` `list_courses` `course_overview` `plan_course` `get_task` `fetch_answer` `prepare_submission` `submit_task` `run_course` `run_status` `run_stop` `get_study_time` `add_study_time` `keepalive_start` `keepalive_stop` `keepalive_status` `ai_complete` `config_get` `config_set` `list_task_types` `ping`。

完整参数以 `GET /api/tools` 或 MCP `tools/list` 返回的 `inputSchema` 为准。

## 配置

`config.toml` 与环境变量：

- `UNIPUS_USERNAME` / `UNIPUS_PASSWORD`
- `[ai]` `base_url`、`model`、`api_key_env` / `api_key`；OpenRouter 默认读取 `OPENROUTER_API_KEY` 或 `run/openrouter.key`
- `[pace]` 停留、间隔与时长校准；`calibrate_duration` 默认开启，按单元目标时长分摊到任务
- `[study]` `enabled`、`report_secs`、`keepalive_secs`
- `[http]` 空 `user_agent` 时按会话轮换独立 UA 与 client hints
- `[hosts]` 可覆盖 SSO/主站/内容/社区/七牛地址，便于本地 Mock 回归

## 文档

- `docs/design.md` 架构与状态机
- `docs/api.md` 三种适配器与工具
- `docs/api-notes.md` 已核实平台接口
- `docs/task-types.md` 题型矩阵
- `docs/study-time.md` 学习时长与保活
- `docs/course-v3.md` v3 协议与提交流程
