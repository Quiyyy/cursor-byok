# 资产说明

资产与当前产品界面一同维护，说明、截图和品牌入口不依赖个人站点。

## 资产清单

| 路径 | 用途 | 更新方式 |
| --- | --- | --- |
| `apps/desktop/src-tauri/icons/icon.svg` | 拱门标准稿，供 README 和平台图标使用 | 修改后重新生成标准尺寸资产 |
| `apps/desktop/src-tauri/icons/icon-small.svg` | 放大线条的小尺寸稿，供非 macOS 标题栏、托盘和 Windows 小图标使用 | 与标准稿同步配色和轮廓 |
| `apps/desktop/src-tauri/icons/*.png`、`*.ico`、`*.icns` | 窗口、托盘与安装包图标 | 由 Tauri icon 工具生成 |
| `images/*-zh.png`、`images/*-en.png` | 概览、模型和插件页截图 | 从当前前端演示模式重新截图 |
| `apps/desktop/src/shared/assets/icons/` | Cursor 产品识别图形 | 仅用于识别对应产品 |
| `apps/desktop/src/shared/assets/provider-icons/` | 服务商品牌标识 | 保持对应服务含义，不作为项目品牌使用 |
| `server/plugins/build-in/*/assets/` | 内置账号插件图标 | 随对应插件更新 |
| `apps/desktop/src/shared/assets/fonts/` | 当前 UI 字体资源 | 单独核对字体来源和分发许可 |
| `server/prompt/cursor/commit/` | 独立 Commit 生成模板 | 保持语义与 LF 换行 |
| `server/native-agent/vendor.bundle.mjs`、`server/native-agent/quickjs.bundle.mjs` | 原生驱动依赖与内置适配、共用的 QuickJS 加载器 | 使用 `node server/native-agent/build.mjs` 生成，保留依赖许可 |

第三方图形、字体和模型权重不因位于本仓库而自动获得项目 MIT 许可。详见[第三方说明](./THIRD_PARTY.md)。

## 应用图标

瓷白底色为 `#F6F5F0`，拱线为 `#2A3C54`，门扇为 `#5278AB`，外框为 `#C3C8CA`。浅色和深色主题共用同一套图标。Windows 和 Linux 标题栏引用小尺寸稿中的 `#arch` 线标，以 21 px 搭配名称并对齐导航。拱线跟随次要文字颜色，门扇在深色主题下使用较亮的靛蓝。托盘使用带瓷白底板的 32 px PNG。

在仓库根目录运行以下命令，使用桌面项目已安装的 Tauri CLI 生成平台图标。

```sh
node apps/desktop/scripts/generate-icons.mjs
```

脚本将中间产物写入 `target/icon-build/`。Windows ICO 的 16、24、32、48 和 64 px 图层使用小尺寸稿，以提高浅色任务栏上的辨识度。桌面宿主在主窗口显示前设置大图标，供 Windows 创建任务栏按钮时使用。较大的 ICO 图层、ICNS 与 128 px 以上的 PNG 使用标准稿。32 px 托盘和 Linux 图标使用小尺寸稿。

## README 截图

截图使用 `apps/desktop/src/demo/` 的内存数据，不连接真实账号。截图规格为 820×558 CSS 像素、浅色主题、Windows 页面布局；可用 2 倍像素密度输出以便阅读。

```sh
npm --prefix apps/desktop run build:demo
python -m http.server 1422 --bind 127.0.0.1 --directory target/docs-site
```

浏览器打开以下入口，分别使用 `zh-CN` 和 `en-US`：

```text
http://127.0.0.1:1422/product-demo/demo/index.html?locale=zh-CN&theme=default-light&platform=windows#/
http://127.0.0.1:1422/product-demo/demo/index.html?locale=zh-CN&theme=default-light&platform=windows#/models
http://127.0.0.1:1422/product-demo/demo/index.html?locale=zh-CN&theme=default-light&platform=windows#/providers
```

文件名对应 `overview`、`models`、`accounts` 和语言后缀。概览演示数据包含几段集中使用期和间隔的空闲日，柱状图和年度热力图按同一份每日用量着色。保留灰色的无活动日期，让读者能分辨活动的时间和强度。

保留标题栏的“演示模式”标识和插件原色，侧栏选中项使用中性色。截图不得包含真实账号、密钥、个人路径、浏览器工具栏或其他应用内容。等图表、字体加载和动画结束后再截取，不通过图片编辑隐藏界面缺陷。

## 发布资产

正式安装包、更新清单与签名由 [.github/workflows/release.yml](../.github/workflows/release.yml) 生成并上传到本仓库 Releases，不提交到 `images/`。

- Windows：NSIS 安装包、便携 ZIP 与签名。
- macOS：Apple Silicon 和 Intel 对应安装资产及更新包。
- Linux：工作流生成的安装包及更新资产。
- 更新清单：`latest.json`、`portable-latest.json`，以及当前仍交付的 `update.json`。

本地调试包位于 `target/`；演示构建、临时截图、私钥和本地数据库不进入版本控制。
