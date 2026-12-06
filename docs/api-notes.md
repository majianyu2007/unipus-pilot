# API 勘察记录

除标注外，结论来自真实页面流量与只读核验。`[已验证]` = 看过请求/响应；`[推断]` = 从页面代码读出，待实测。

## 1. 登录

`[已验证]` `POST https://sso.unipus.cn/sso/0.1/sso/login`

```json
{"username":"...","password":"...","remember":true,"agreement":true,"service":"https://uai.unipus.cn/home"}
```

返回 `rs.jwt`、`rs.openid`。后续请求带 Cookie，CLI 持久化 CookieJar 即可。

`[已验证]` `GET https://uai.unipus.cn/api/account/user/info` 返回 `value.userInfo.appUserId/ssoId/name`。

## 2. 业务鉴权 token

`[已验证]` 答案、内容、媒体接口要求 `x-annotator-auth-token`：

- HS256，secret `a824b379f126b8b7aa5e33dee83fb0a05aa7462c`
- payload：`open_id`、`exp=now+1y`、`iss=c4f772063dcfa98e9c50`、`aud=edx.unipus.cn`
- 移动端接口另带普通 `Authorization`（Cookie jwt）与 `appid: undefined`

## 3. 课程与进度

`[已验证]`

- `GET /api/cmgt/course/getCourseListByStudent` → 课程、教程、`strategyId`、`course-v2:`/`course-v3:` 标识
- `GET /course/api/course/{instanceId}/default` → 整棵课程树，leaf 带 `base`、`question_num`
- `GET /course/api/v2/course_progress/{instanceId}/{unitId}/{openId}/default` → 每 leaf 的
  `duration`、`strategies.required`、`start_time`、`end_time`、`state`
- `GET /course/api/v2/course_progress/{instanceId}/{leafId}/{openId}/default` → 单元内明细

`required` 直接来自进度接口，教师策略接口可选。

## 4. 内容与答案

`[已验证]`

- `GET /course/api/v3/content/{instanceId}/{taskId}/default`
  - 返回 `{code:0, content:"unipus.<hex>", k}`
  - 解密：AES-128-ECB，密钥 `1a2b3c4d` + `k`，NoPadding，去尾 0
  - 明文为题目数组，`content` 字段内有 `replyType`，`answer` 专题另给（部分题型为空）
- `GET /course/api/v3/answer/{instanceId}/{taskId}/default`
  - 同样 `unipus.` 加密；`code=0` 即为支持
  - 答案结构：`children[].answers[]`（多解/多空）、`analysis`（简答/写作/翻译）、
    `children[].answersExtra.records[]`（改错）
- `GET /api/mobile/user_module/{instanceId}/{taskId}-{version}` → 已提交作答与记录 URL
- `GET /api/mobile/user_module/{instanceId}/{taskId}-review-version` → 当前版本引用

口语任务的内容接口实测返回 `code=1` 空体，内容改从 `user_module` 的 `quesData` 取；`[推断]` 其余口头题型同样处理。

## 5. 提交

`[已验证]` `POST /course/api/v3/newExploration/submit`

```json
{
  "quesDatas": [{
    "instanceId": "1475326454507175943",
    "answer": "{\"value\":[],\"children\":[{\"value\":[\"B\"],\"isDone\":true}],\"progress\":{},\"record\":{\"url\":\"\"}}",
    "context": "{\"state\":\"submitted\"}",
    "contextVersion": 0,
    "answerVersion": 0
  }],
  "isCompleted": [true],
  "thirdPartyJudges": "[]",
  "submitType": 1,
  "hideLoading": false,
  "associationGroupId": "",
  "courseId": "course-v2:...",
  "openId": "...",
  "version": "default"
}
```

- 只读/观看题：`quesDatas=[]`、`submitType=2`、`version="default"`
- `600001` / `600002`：提交过快，退避 120s
- 响应 `data.state.scoreAvg`、`data.state.score[]`、`state.extendData.summary.answerList`；全 0 应暂停

## 6. 媒体上传（口语/文件）

`[已验证]` 三段式，可完全绕开腾讯 SOE：

1. `GET /media/user_resource/cms/token?name=&filetype=audio&isconvert=0&courseid=&userid=`
   → `upToken`、`fileKey`、`domain`
2. 直接 `POST https://upload.qiniup.com`（multipart：`token`、`key=fileKey`、`file`）
   - token scope `edxmedia`，带回调 `http://ucontent-cb.unipus.cn/user_resource/ucb`
   - 回调体含 `userid`、`courseid`、`filetype`
3. `POST /media/user_resource/fetch {fileKey, domain, fileType, userid, courseid}` → 转存到 `course.media.unipus.cn`

也可对公网 URL 直接调 `fetch {url,...}`；`data:` URL 会 414。

`[已验证]` 录音评分：`POST /course/api/v3/voiceEvaluation`
`{block_id: <unitId>, score_details: ["<json>"], course_id}`；响应 `code=0` 的 `data` 为评测 ID。每条 detail 除 `url`、`specific_scores`、`recordDetail` 外可带 `text`、`type:1`、`score` 与逐词 `recordDetail.details`。
口语提交用 `submitType:1`；`thirdPartyJudges` 的录音项为 `{value:"", reply_type:"record", specific_scores, payloads:[detail]}`。

`[已验证]` 播放器原始链路（备选）：`zt.unipus.cn/soe/api/acquire|release|log` + `TencentSOE-0.1.3.js`（TC3 签名，STS 凭证）。

## 7. 讨论区

`[推断]` 来自 `uai-bbs.js`：

`bbs` 实际为 `https://ucloud.unipus.cn`，必须带 `u-platform: 2`、`u-app-id: 1501` 与 JWT：

- `POST /api/bbs/utopic/page`（`courseId`、`groupId`、`classId`、`curriculaId`、`aiCourseId`、`type:2`）
- `POST /api/bbs/utopic/add`（同上 + `title`、`content`）
- `POST /api/bbs/ureply/add`（同上 + `topicId`、`content`、`contentType:1`）

响应 `code=1` 表示成功；话题 id 在 `value.utopics[0].topicId`。
- 轮询 `utopic/page`、`ureply/top/page`
- `10001/10002` 对 add 视为成功

需要按页面实际 header（`classId`、`groupId`）补齐。

## 8. 学习时长与全景

- 总/单元情形：`GET https://ucloud.unipus.cn/api/tla/learningDetail/studyRecord/totalAndUnitSituation?id=<curriculaId>&appUserId=&ssoId=`
- 单元任务情形：`GET .../studyRecord/unitTaskSituation?id=&nodeId=&appUserId=&ssoId=&resourceId=`
- 时长上报：`POST https://ucontent.unipus.cn/api/mobile/user_module/{courseId}/{groupId}/duration/`，`{delta,version,deltaConsistency}`；签名为 HMAC-SHA256 hex，细节见 `docs/study-time.md`
- course-v3 列为后续版本，本节保留协议调查记录。

## 9. 已知端点清单

| 用途 | 方法 | 路径 |
|---|---|---|
| 课程列表 | GET | `/api/cmgt/course/getCourseListByStudent` |
| 教程详情 | GET | `/api/cmgt/course/getCourseResourceInfoById/{id}` |
| 必修策略（可选） | POST | `/api/tla/courseStudyStrategy/detail` |
| 课程树 | GET | `/course/api/course/{cid}/default` |
| 任务时间 | GET | `/course/api/v2/course_progress/{cid}/{unit}/{openId}/default` |
| 内容 | GET | `/course/api/v3/content/{cid}/{task}/default` |
| 答案 | GET | `/course/api/v3/answer/{cid}/{task}/default` |
| 提交 | POST | `/course/api/v3/newExploration/submit` |
| 语音评测 | POST | `/course/api/v3/voiceEvaluation` |
| 媒体 token | GET | `/media/user_resource/cms/token` |
| 媒体转存 | POST | `/media/user_resource/fetch` |
| 在线学习（时长） | POST | `/api/tla/courseStudy/activeOnlineTrade` |
| 学习条件 | POST | `/api/tla/courseStudy/onlineTradeCondition` |

| 学习时长概览 | GET | `/api/tla/learningDetail/studyRecord/totalAndUnitSituation` |
| 时长上报 | POST | `/api/mobile/user_module/{cid}/{task}/duration/` |
| v3 阅读令牌 | POST | `/course/api/v3/ipublish/token` |
