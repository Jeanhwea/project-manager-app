# pma 快速上手（Agent）

`pma` 管理一个或多个 Git 仓库。用 `pma --help` 查看全部命令，用 `pma agent` 或 `pma guide` 离线查看本手册。

## 先看本地状态

```sh
pma status .            # 确认仓库路径、分支、工作区状态和远端
pma branch list .       # 列出本地分支，标出当前分支
pma snap list .         # 在项目根目录查看快照，#0 是最新一条
pma help sync           # 查看同步参数，也可用 pma sync --help
```

`status`、`branch`、`sync`、`doctor` 和 `clean` 在路径为 `.` 时先向上找仓库根目录。
批量处理时，先用 `pma status -m 3 ./repos` 核对清单，后续命令沿用相同路径和深度。
起始目录算第 1 层，默认搜 3 层，遇到仓库就停止向下搜索。

## 按任务选一条预览

```sh
pma sync --dry-run .                    # 核对拉取和推送的目标远端
pma s -a -j 4 --dry-run ./repos         # 并发预览多个仓库，包含其他本地分支
pma doctor --fix --dry-run .            # 查看哪些跟踪关系或远端名称会变更
pma clean --dry-run .                   # 核对待删除的本地和远端分支
pma snap create --dry-run .             # 预览 git add . 和快照提交
pma release --init --dry-run            # 输出自动发现的版本文件清单（JSON）
pma release patch --dry-run             # 在 master 上预览版本更新和 Git 操作
```

同步、诊断和清理在预览时也可能查询远端。远端不可达时先暂停清理。

## 核对发布范围

游戏发版时核对 CMake、Android 和 Apple 的版本及构建号。引用变量的配置由构建脚本生成。
Cocos Creator 项目用 `package.json` 顶层 `version` 管理游戏版本。清单包含非空 `uuid` 和有效的 `creator.version` 时，首次发布可在 `name` 后补齐缺失的顶层版本。没有 `name` 时插在首位，编辑器版本保持原样。

发布时显式指定的文件优先，其次是 `.pma.json` 的 `files`，最后才是自动探测。
预览中逐项核对文件来源、工程类型、版本字段、静态构建号和差异行号。自动探测到根项目或子项目的版本冲突时，先缩小发布清单。损坏的配置、已有暂存改动、待发布文件中的未提交编辑会阻止发版，不要替用户清空暂存区。
多项目仓库先用 `pma release --init --dry-run` 查看候选，再用 `pma release patch --dry-run` 核对实际范围。根项目没有静态版本时，pma 才会查找各级子项目清单。子项目版本不一致时，用 `.pma.json` 或命令行选择需要一起发布的文件。
锁文件由包管理器在所有清单更新后统一刷新。检查预览中的工作区锁文件，尤其注意本地路径依赖和 `--no-root` 的目录边界。
预览和正式发布都会检查版本文件。若提示无法更新，先检查报错路径中的版本是否为静态值、是否有重复声明，再用 `pma re patch 文件路径 --dry-run` 单独复核。

## 读懂执行计划

先核对概览里的仓库路径、数量和并发度。并发时按清单编号识别仓库，输出可能按完成顺序出现。以下是在仓库父目录执行 `pma s -a -j 4 --dry-run .` 的日志片段。

```text
# 2 apps/api
==> (cd apps/api && git ls-remote --heads origin)
~~> 仅预览 / 5 项操作 / 拉取当前分支 -> 拉取标签 -> 推送

## 2.1 拉取当前分支
~~> (cd apps/api && git pull origin master)
~~> (cd apps/api && git pull)

## 2.2 拉取标签
~~> (cd apps/api && git fetch origin --tags)

## 2.3 推送
~~> (cd apps/api && git push --all origin)
~~> (cd apps/api && git push --tags origin)
```

- `# 2` 对应清单中的第 2 个仓库，`## 2.1` 是该仓库的第 1 个步骤。单仓库和发版从 `# 1` 开始。空阶段和纯提示不占步骤号。
- `==>` 表示实际执行的命令，`~~>` 表示预览。上例中只有查询远端分支的命令实际运行。加 `-v` 可在 stderr 查看本地 Git 查询，`pma release --init --dry-run` 的 stdout 仍是纯 JSON。
- 并发命令中的 `==>  1 | git push …` 和 `==> 12 | git push …` 按本组任务总数对齐。按竖线左侧的编号匹配命令和回显，仓库编号见上方标题。

## 执行和汇报

- 多仓库默认串行，发版默认最多并发 4 个独立任务。`-j 1` 串行，`-j 0` 按 CPU 线程数选择。不同远端可以并发推送，同一远端先推标签再推分支。
- 同步可能推送全部分支和标签。发布会提交、打标签，默认推送到所有远端。
- 仅在授权范围内去掉 `--dry-run` 执行。不要自行添加 `-D`、`--yes` 或 `--force`。
- 逐仓库核对 `OK`、`WARN`、`ERROR`、`SKIP` 和 `INFO`。部分失败或未找到仓库时，退出码仍可能为 0。汇报时注明仓库、步骤号、失败命令及已完成的操作，区分仅预览、本地完成和远端推送成功。
