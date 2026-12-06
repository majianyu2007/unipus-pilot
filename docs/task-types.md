# 题型矩阵

以下策略适用于 course-v2；course-v3 列为后续版本。

| base | 策略 |
|---|---|
| `single-choice` | `children[].answers[0]` 单选 |
| `multichoice` | 单 child，value 为字母数组 |
| `basic-scoop-content` / `*-dropdown` / `fillblank-scoop-dropdown` / `material-banked-cloze` | 按空位顺序填 |
| `sequence` | 答案序列 |
| `text-macth` | 逐项匹配 |
| `revise-mistake` | `answersExtra.records[]` 的 `{index,type,value}` |
| `short_answer` / `translation` / `writing` | 优先题库分析文本；文本缺失时 AI |
| `discussion` | AI 评论 → BBS 话题/回复 |
| `oral-sentence` / `video-dub` | 逐句 TTS → 七牛上传 → 评测 |
| `oral-personal-state` | AI 口语稿 → TTS → 上传 → 评测 |
| `multiFileUpload` | AI 短文 → PDF → 上传 → `record.url` |
| `exit-ticket` | 空位为零时按预设空提交 |
| `evaluation` | 量表题，提交体保留 |
| `video-point-read` / `text-learn` / `vocabulary` / `rich-text-read` / `input` | 预设空提交 |
| `unknown` | 跳过并记录 |

## AI 触发

- v2：题库答案优先；仅缺失文本、必修讨论、口语稿和上传需要 AI。
- AI 密钥缺失时上述任务跳过，流程继续。

## 媒体链路

```
文本 → TTS/AI PDF → media token → 七牛 upload → media/fetch
     → voiceEvaluation(可选) → 提交 record.url
```

## 预设提交

观看类任务发送 `quesDatas=[]`、`submitType=2`。空位为零的 `exit-ticket` 同样处理。
