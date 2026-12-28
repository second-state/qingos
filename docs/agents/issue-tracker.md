# Issue 跟踪：GitHub

这个仓库的 issue 和需求都是 GitHub issue（second-state/qingos）。所有操作用 `gh`。

## 约定

- **建 issue**：`gh issue create --title "..." --body "..."`，多行正文用 heredoc。
- **读 issue**：`gh issue view <编号> --comments`，评论用 `jq` 过滤，标签也一起取。
- **列 issue**：`gh issue list --state open --json number,title,body,labels,comments --jq '[.[] | {number, title, body, labels: [.labels[].name], comments: [.comments[].body]}]'`，按需加 `--label`、`--state`。
- **评论**：`gh issue comment <编号> --body "..."`
- **加 / 去标签**：`gh issue edit <编号> --add-label "..."` / `--remove-label "..."`
- **关闭**：`gh issue close <编号> --comment "..."`

仓库从 `git remote -v` 推断；在克隆里跑 `gh` 会自动认出来。

## PR 是否当作需求入口

**PRs as a request surface: no.**（如果要把外部 PR 当作功能请求走 triage，改成 `yes`；`/triage` 读这个开关。）

设为 `yes` 时，PR 和 issue 用同一套标签和状态，换成 `gh pr` 的对应命令：

- **读 PR**：`gh pr view <编号> --comments`，看 diff 用 `gh pr diff <编号>`。
- **列出待 triage 的外部 PR**：`gh pr list --state open --json number,title,body,labels,author,authorAssociation,comments`，只留 `authorAssociation` 是 `CONTRIBUTOR`、`FIRST_TIME_CONTRIBUTOR`、`NONE` 的（去掉 `OWNER`/`MEMBER`/`COLLABORATOR`）。
- **评论 / 标签 / 关闭**：`gh pr comment`、`gh pr edit --add-label`/`--remove-label`、`gh pr close`。

GitHub 的 issue 和 PR 共用一套编号，光说 `#42` 可能是两者之一：先 `gh pr view 42`，不是再 `gh issue view 42`。

## skill 说「发布到 issue 跟踪」时

建一个 GitHub issue。

## skill 说「取相关工单」时

跑 `gh issue view <编号> --comments`。

## Wayfinding 操作

给 `/wayfinder` 用。**地图**是一个 issue，下面挂若干**子 issue** 当工单。

- **地图**：一个打了 `wayfinder:map` 标签的 issue，正文是 Notes / Decisions-so-far / Fog 三段。`gh issue create --label wayfinder:map`。
- **子工单**：用 GitHub sub-issue 挂到地图下（`gh api` 调 sub-issues 接口）。没开 sub-issue 的话，在地图正文的任务列表里加上它，并在子 issue 正文开头写 `Part of #<地图>`。标签：`wayfinder:<类型>`（`research`/`prototype`/`grilling`/`task`）。被认领后指派给负责推进的人。
- **阻塞**：用 GitHub **原生 issue 依赖**，界面上看得见。加一条边：`gh api --method POST repos/<owner>/<repo>/issues/<子>/dependencies/blocked_by -F issue_id=<阻塞者的数据库 id>`，这里要的是数字**数据库 id**（`gh api repos/<owner>/<repo>/issues/<n> --jq .id`），*不是* `#编号`也不是 `node_id`。GitHub 的 `issue_dependencies_summary.blocked_by` 只算还开着的阻塞者，以它为准。没有依赖功能时，在子 issue 正文开头写一行 `Blocked by: #<n>, #<n>`。所有阻塞者都关了才算解锁。
- **前沿查询**：列出地图下还开着的子 issue（`gh issue list --state open`，限定在地图的 sub-issue 或任务列表里），去掉有未关阻塞者的（`issue_dependencies_summary.blocked_by > 0`，或 `Blocked by` 行里有还开着的）和已有指派人的；按地图里的顺序取第一个。
- **认领**：`gh issue edit <n> --add-assignee @me`，这是本次会话的第一个写操作。
- **结案**：`gh issue comment <n> --body "<答案>"`，然后 `gh issue close <n>`，再在地图的 Decisions-so-far 里追加一条指针（要点 + 链接）。
