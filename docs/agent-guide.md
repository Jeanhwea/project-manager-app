# pma 快速上手

## 确认范围

```sh
pma status .                  # 查看分支、工作区和远端
pma status -m 3 ./repos       # 核对仓库清单
pma branch list .             # 列出本地分支
pma snap list .               # 查看快照，#0 最新
pma help sync                 # 查看子命令参数
```

批量命令用 `.` 时先向上找仓库根目录。向下扫描默认 3 层，起点算第 1 层，遇到仓库停止下探。

## 预览操作

```sh
pma sync --dry-run .                # 同步当前分支和标签
pma s -a -j 4 --dry-run ./repos     # 并发预览，包含其他本地分支
pma doctor --fix --dry-run .        # 检查修复计划
pma clean --dry-run .               # 核对待删除的本地和远端分支
pma snap create --dry-run .         # 查看暂存和快照提交
pma re --init --dry-run             # 列出候选版本文件（JSON）
pma re patch --dry-run              # 在 master 上核对发版差异
```

`==>` 实际执行，`~~>` 仅预览。同步、诊断和清理预览仍可能查询远端。远端不可达时暂停清理。默认隐藏内部查询，`-v` 在 stderr 显示本地和远端 Git 查询命令。

## 核对发版

- 文件优先级为命令行、`.pma.json` 的 `files`、自动探测。根项目无静态版本时才查子项目。版本冲突时缩小范围。
- 核对版本字段、构建号、差异和工作区锁文件。遇到暂存改动或未提交编辑时保留现场。检查动态值、重复声明和 `--no-root` 边界。
- Cocos Creator 只改 `package.json` 顶层 `version`。非空 `uuid` 和有效 `creator.version` 可识别项目，首次补齐放在 `name` 后，无 `name` 时放首位。编辑器版本保持原样。

## 执行与结果

- 获得授权后去掉 `--dry-run`，不要自行添加 `-D`、`--yes` 或 `--force`。同步可能推送全部分支和标签。发版默认提交、打标签并推送所有远端。
- 多仓库默认串行，发版默认并发 4。`-j 1` 串行，`-j 0` 自动。每个远端先推标签，再推分支。
- 先看操作范围和仓库清单，再看步骤和命令。单仓库直接列步骤，多仓库的 `2.1` 是第 2 个仓库的第 1 步。并发时按 `|` 左侧编号匹配回显。
- 末尾汇总数量与总耗时，失败时附命令、退出码或错误原因及日志末尾。可用 `pma s --dry-run > preview.log` 保存预览。
- 逐仓库核对 `OK`、`WARN`、`ERROR`、`SKIP` 和 `INFO`。退出码 0 仍可能有跳过或部分失败。汇报完成范围、失败步骤和推送结果。
