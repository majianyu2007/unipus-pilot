# 设计

## 分层

```
main / MCP / HTTP
        │
   Engine::dispatch(tool, params, session_id)
        │
 Session { App, RunState, Keepalive }
        │
 App { Http(client+jar+hints), Session, Stats, Prepared }
        │
 catalog / answer / fill / submit / runner / study / media / ai
        │
      api paths / crypto / model
```

- `Engine` 持有 `session_id → SessionSlot`。每个 Slot 独立持有 CookieJar、Cookie 文件、UA/客户端提示、平台限流闸门、`run_status` 与保活任务。
- `session_id` 只允许 1-40 位 `[A-Za-z0-9_-]`。缺省 `default`。
- HTTP、MCP、JSONL 都只做协议适配，业务全部经 `dispatch`；HTTP 暴露全部工具。
- `Hosts` 可覆盖 SSO/主站/内容/社区/七牛地址，用于本地双会话 Mock 回归。

## 引擎识别

`course-v2` 与 `course-v3` 由 `instanceId` 决定。v0.1 只支持 V2：

- 课程列表过滤 V3 资源；指定 V3 ID 的工具调用返回 `unsupported_course`。
- 内容与答案的路径仍含 `/course/api/v3/content|answer`；API 路径版本与课程引擎版本各自独立。
- V2 提交使用 JWT 与 `version=default`；底层提交器也拒绝 V3，避免绕过适配器限制。

## 计划与状态

课程树 leaf 带 `duration`、`finishProgress`、`score`；进度接口带 `required`、`perm`、`start_time`、`end_time`、`pass`。

状态映射：

| 条件 | status |
|---|---|
| `perm=0` | `locked` |
| `start_time>now` | `not_started` |
| `end_time>now` | `expired` |
| 其他 | `open` |

计划默认纳入权限内、截止前、已开启的必修任务；`task_ids` / `units` 收窄范围，重做由 `redo_completed` 控制。`task_ids` / `units` 可收窄范围。

## 执行状态机

```
Plan → Fetch → (AI/附件) → Fill → Validate → Dwell+报时 → Submit → Verify
                                   │            │
                                   └─ 缺失 ──→ Skipped
```

- 提交前过令牌桶；`600001/600002/429` 暂停整轮并保留原因。
- 提交响应带分数时按分数判断；空响应单独处理。
- 零分且 `pause_on_zero_score` 时暂停。

## 失败策略

| 情况 | 行为 |
|---|---|
| 陌生题型 | 跳过并记录 |
| 答案缺失 | 默认跳过提交 |
| 需要 AI 而密钥缺失 | 跳过该任务，继续 |
| 限流 | 停止本轮，状态 `paused` |
| 网络短时失败 | 只对读请求退避重试 |
| 提交/发帖/上传失败 | 留待下次运行重试 |

## 断点

`run/journal.jsonl`（非默认会话为 `run/journal-<session>.jsonl`）逐任务追加。重启按 `pass` 与计划规则跳过已完成项。
