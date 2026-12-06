# 学习时长与保活

## 上报

平台以任务组为单位累计学习秒数：

```
POST /api/mobile/user_module/{courseId}/{groupId}/duration/
{"delta":30,"version":"<user_module state.version>","deltaConsistency":"<HMAC-SHA256(hex)>"}
```

- 签名密钥来自旧版 Web 包：`delta` 字符串的 HMAC-SHA256，输出 hex。
- `version` 取 `GET /api/mobile/user_module/{courseId}/{groupId}/` 的 `data.state.version`。
- 执行期间由后台计时器按 `[study].report_secs` 周期上报，停止时结束。
- `add_study_time` 手动叠加并读回总时长；`get_study_time` 单独读回。
- 实测上报后读回的 `applied` 曾为 0，增量是否入账待平台读数复核；累计以读数为准。

## 读回

`GET /api/tla/learningDetail/studyRecord/totalAndUnitSituation?id=<curriculaId>&appUserId=&ssoId=`

返回 `value.totalDetail.duration` 与 `value.unitList[].duration`。`get_study_time` 只暴露时长、完成度和分数，省略个人信息。

## 保活

`keepalive_start` 为指定会话启动后台循环，周期请求当前用户信息；`keepalive_stop` 中止；`keepalive_status` 查询。默认周期 `[study].keepalive_secs`（60 秒），可传 `seconds` 覆盖，下限 10 秒。

保活只维持登录态。
