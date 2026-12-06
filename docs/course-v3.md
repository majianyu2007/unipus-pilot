# course-v3

v3 教材采用另一套题目组件，JSON 接口与 v2 同源：

- 内容：`GET /course/api/v3/content/{courseId}/{taskId}/default?unit={unitId}`
- 答案：`GET /course/api/v3/answer/{courseId}/{taskId}/default?unit={unitId}`
- 加密：AES-128-ECB，`1a2b3c4d + k`，去除尾部 0

v2 提交端点直接提交 v3 会返回 `110004 教程类型异常`。v3 提交步骤如下：

1. `POST /course/api/v3/ipublish/token`，body `{courseId, readerType:1}`，取 `data.token`。
2. 课程树根节点 `externalId` / `externalVersion` 是教材外部标识与版本。
3. 任务最近的父节点 `externalNodeId` 是 `chapterId`；单元 ID 用作回退。
4. 任务 `externalNodeId` 是 `nodeId==ipubNodeId` 形式；`==` 前一段是 `groupId`，答案按 `questionId` + 子项 `childId` 组装为 `userAnswers`。
5. 从进度接口取 `rt.publish_version` 同时作为 `version`、`versionNumber`、`chapterVersionNumber`。
6. 提交体还需 `openId`、`courseId`、`submitType`。
7. `POST /course/api/v3/newExploration/submit`，`Authorization` 使用阅读令牌而非 JWT。
8. 空响应或 `code=0` 视为接收，分数留给平台。

提交端点会按顺序校验：`openId` → `courseId` → `version` → `submitType` → 发布记录（`No record in db`）。当前真实请求已越过前四项，停在发布记录查找；`groupId`/`chapterId`/版本号仍以平台实际提交为准。

## 题型处理

- 文本/翻译/写作/个人陈述/多文件上传：一律 AI 生成。
- 口语：AI 稿 → TTS → 上传 → 评测。
- 客观题：题库答案。
- 讨论：AI 评论 → BBS。

## 状态

v3 课程进度与 v2 同接口，`perm`、`start_time`、`end_time`、`pass` 语义一致。
