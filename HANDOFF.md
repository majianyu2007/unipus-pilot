# 交接

## 入口

- `target/debug/unipus-pilot api`：行式 JSONL。
- `target/debug/unipus-pilot mcp`：MCP stdio。
- `target/debug/unipus-pilot http --port 8765`：本机 HTTP，需 `UNIPUS_HTTP_TOKEN`。

三者共享 `Engine::dispatch`。所有会话工具接受 `session_id`。

## 覆盖

v0.1 面向 course-v2：计划、答案、提交、全景、范围执行、学习时长上报与读回、后台保活。course-v3 列为后续版本，协议调查见 `docs/course-v3.md`。

## 已验证

- 离线：`cargo test --locked`（adapter、限流、多会话隔离、签名、MCP/JSONL 一致性）。
- 真实只读：课程列表、V2 课程全景。
- 真实写入：V2 提交成功。

## 本地文件

`config.toml`、`run/cookies.json`、`run/openrouter.key` 留在本地。Cookie 按会话派生为 `run/cookies-<session>.json`。
