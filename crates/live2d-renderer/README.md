# Ayagami Live2D 渲染

`live2d-renderer` 使用 [Ayagami 0.2.0](https://github.com/AyagamiDev/ayagami/tree/0.2.0) 解析和驱动模型，用 wgpu 的 Vulkan 后端离屏渲染。构建需要 Rust 1.97 或更新版本。运行需要 Vulkan loader 和 wgpu 支持的驱动，也可使用 Mesa lavapipe。离屏渲染无需图形会话。

`Runtime::load` 读取可信模型目录中的 `.model3.json`、MOC3 和纹理。模型可声明动作、表情、物理和姿态文件，资源引用必须是模型目录下的相对路径。物理输入支持 Ayagami 的 `X` 和 `Angle` 类型。`Model::render` 输出从上到下紧密排列的预乘 RGBA8 帧。`terminal` 用同一帧生成 `wl_shm` 缓冲和输入区域。

可通过 PCI 地址（如 `0000:04:00.0`）或 DRM render node（如 `/dev/dri/renderD128`）选择驱动报告了相应信息的适配器。指定适配器不可用时返回错误。自动选择优先使用硬件驱动。软件适配器没有 PCI 或 DRM 标识。

## 离屏验证

```sh
cargo test --locked -p live2d-renderer
cargo run --locked -p live2d-renderer --example offscreen -- "$MODEL" model.png
```

测试使用 [合成模型](<tests/fixture/fixture.model3.json>)。如需固定 Mesa lavapipe，在 Arch 上将 `VK_DRIVER_FILES` 设为 `/usr/share/vulkan/icd.d/lvp_icd.json`。示例将 640×640 帧转换为直通 alpha 后保存 PNG。将 `MODEL` 指向自备的 `.model3.json`，可在输出路径后传入 `GROUP INDEX FRAMES` 播放相应动作。动作索引从 0 开始。
