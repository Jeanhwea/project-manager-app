# 注意事项

- 使用 pma 前可运行 `cargo run -- guide` 查看[快速上手手册](docs/agent-guide.md)，已安装时直接运行 `pma guide`。
- 注意：文件使用 UTF8 编码，在 Windows 下不要使用 GBK 编码，不要添加 BOM 文件头
- 这是一个使用 cargo 管理的 rust 命令行项目
- 注释规范: 每个文件顶部写 `//!` 模块说明; 公开的类型和函数写 `///` 文档注释; 非显而易见的逻辑写行内注释
- 注释用中文, 简洁准确, 点到为止, 不要复述代码本身; 显而易见的语句不写注释
- 修改完成使用下面命令检查有无错误，并修复错误
```shell
   cargo fmt --all --check
   cargo clippy --all -- -D warnings
```
