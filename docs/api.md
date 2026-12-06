# 接口

三种适配器共享 `Engine::dispatch` 和同一份 `Engine::tools()`：

- JSONL：stdin 一行 `{"tool":"…","params":{…}}`，stdout 一行 `{"ok":true,"result":…}`。
- MCP stdio：JSON-RPC 2.0；`tools/call` 的应用结果在 `content[0].text`。
- HTTP：`POST /api`，请求体同上；`GET /api/tools` 返回工具定义。

HTTP 暴露全部 Engine 工具。请求上限 16 MiB，错误消息原样透传。

v0.1 仅支持 course-v2。`list_courses` 隐藏 V3 资源及仅含 V3 的课程；指定 V3 ID 的课程工具在登录和联网前返回 `unsupported_course`。`dry_run` 同样受此限制。

## 鉴权

```bash
export UNIPUS_HTTP_TOKEN="$(openssl rand -hex 32)"
unipus-pilot http --port 8765
curl -H "Authorization: Bearer $UNIPUS_HTTP_TOKEN" http://127.0.0.1:8765/api/tools
```

只监听回环地址。任意工具的错误码映射：

| code | HTTP |
|---|---|
| `bad_params` | 400 |
| `unauthorized` | 401 |
| `not_found` / `unknown_tool` | 404 |
| `rate_limited` | 429 |
| 其他 | 500（含真实 message） |

## 会话

所有会话工具接受 `session_id`（默认 `default`）。登录态、Cookie 文件、UA、限流和运行状态按会话隔离。

```json
{"tool":"login","params":{"session_id":"acc-b","username":"…","password":"…"}}
```

`session_list` 列出进程内会话；`logout` 清空指定会话登录态。

## 工具

查询：`ping` `session_list` `session_status` `config_get` `list_task_types` `list_courses` `course_overview` `plan_course` `get_task` `fetch_answer`

写入：`login` `logout` `import_cookies` `config_set` `prepare_submission` `submit_task` `run_course` `run_status` `run_stop` `add_study_time` `keepalive_start` `keepalive_stop`

AI：`ai_complete`

`run_course` 默认直接执行；`dry_run:true` 只解析计划与答案。范围参数：`task_id`、`task_ids`、`units`、`max_tasks`。

`course_overview` / `get_study_time` 只读；`add_study_time` 按 `seconds` 叠加并读回。

## 返回约定

- 返回内容省略密码、JWT、Cookie；配置读取中密码与 AI key 为 `***`。
- `inputSchema` 是唯一契约；改工具必须同步本文与 `docs/design.md`。
