# pma 快速上手（Agent）

`pma` 管理一个或多个 Git 仓库。用 `pma --help` 查看全部命令。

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
pma doctor --fix --dry-run .            # 查看哪些跟踪关系或远端名称会变更
pma clean --dry-run .                   # 核对待删除的本地和远端分支
pma snap create --dry-run .             # 预览 git add . 和快照提交
pma release --init --dry-run            # 输出自动发现的版本文件清单（JSON）
pma release patch --dry-run             # 在 master 上预览版本更新和 Git 操作
```

同步、诊断和清理在预览时也可能查询远端。远端不可达时先暂停清理。
游戏发版时核对 CMake、Android 和 Apple 的版本及构建号。引用变量的配置由构建脚本生成。
发布时显式指定的文件优先，其次是 `.pma.json` 的 `files`，最后才是自动探测。
预览和正式发布都会检查版本文件。若提示无法更新，先检查报错路径中的版本是否为静态值、是否有重复声明，再用 `pma re patch 文件路径 --dry-run` 单独复核。

## 执行和汇报

- `[DRY]` 和 `~~>` 表示预览。只需分析时，到此为止。
- 同步可能推送全部分支和标签。发布会提交、打标签，默认推送到所有远端。
- 仅在授权范围内去掉 `--dry-run` 执行。不要自行添加 `-D`、`--yes` 或 `--force`。
- 逐仓库检查输出，汇报已执行、跳过和失败的操作。部分失败或未找到仓库时，退出码仍可能为 0。
