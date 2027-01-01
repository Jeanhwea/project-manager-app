# 注意事项

- `pma agent` 和 `pma guide` 共用编译时内嵌的[操作手册](docs/agent-guide.md)。在源码目录运行 `cargo run --quiet -- agent` 可查看当前内容。
- 终端输出约定见 [S02 终端日志与并发执行](docs/spec/S02.终端日志与并发执行.md)。修改日志时同步核对手册示例和 `tests/terminal.rs`。
- 注意：文件使用 UTF8 编码，在 Windows 下不要使用 GBK 编码，不要添加 BOM 文件头
- 这是一个使用 cargo 管理的 rust 命令行项目
- 注释规范: 每个文件顶部写 `//!` 模块说明; 公开的类型和函数写 `///` 文档注释; 非显而易见的逻辑写行内注释
- 注释用中文, 简洁准确, 点到为止, 不要复述代码本身; 显而易见的语句不写注释
- 修改完成使用下面命令检查有无错误，并修复错误
```shell
   cargo fmt --all --check
   cargo clippy --all -- -D warnings
```
