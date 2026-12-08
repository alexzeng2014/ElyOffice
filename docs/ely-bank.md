# ely-bank

试题库桌面应用。M0–M4 的核心链路已实现：多库、导入、只读视图、DOCX/PDF 自动切题、确认与手工修正、导出。

## 范围

- 一个试卷一条主记录，原始文件只读保存，不物理切割。
- Word 显示与复制走 LOK 原始 DOCX/DOC；PDF 走 MuPDF。
- 多个数据库：题库可放在移动硬盘，应用可打开、切换不同的库。
- 不做 OCR、在线协作、题目内容抽取。

## 应用与外壳

- `AppId::Bank`（`ElyBank` / `ely-bank`），`apps/ely-bank` 一个二进制。
- 按 2026-12-08 的决定，M0 不改 `packaging/apps.tsv`、图标与 README 的“八应用”表述；并入安装包在 M1 产品形态确定后。
- 启动时接受命令行里的 `.docx`/`.doc`/`.pdf`，直接只读打开；没有文件时进入数据库窗口。
- 用户可见文案走 `ely_ui::i18n`，bank 文案有八种语言。

## 引擎

- LOK：开发用 `engines/lo-src/instdir`（官方 0.1.20 Windows 安装包内的同版本内核，26.2.6.3，BuildId `8221e31`），worker 由本仓库构建；握手、页矩形与复制均通过真实测试。
- MuPDF：按 `scripts/fetch-references.sh mupdf`、`scripts/build-mupdf.sh` 从钉住的源码构建到 `engines/mupdf-build`，`cargo build -p ely-pdf-worker` 生成 worker。
- 测试须设 `ELY_LOK_DIR`、`ELY_LOK_WORKER`、`ELY_PDF_WORKER`；缺引擎时按仓库规则 SKIP 或失败。

## M0 已做

- `apps/ely-bank`：空壳窗口 → 打开 DOCX/DOC（LOK，只读）与 PDF（MuPDF）。
- `LokView` 页面窗口：`page_window()` / `set_page_window()`，默认 `None`，ElyDoc 行为不变；滚动被钳制在窗口页区间。真实引擎测试：`view::tests::window::a_page_window_clamps_scroll_to_its_pages`。
- `CLIP_MIMES` 增加 `text/rtf`。实测本版 LOK 的 DOCX/FODT 复制只返回 `text/html` 与 `text/plain;charset=utf-8`，**不返回 RTF**；因此仍走 HTML + 文本，不实现 RTF 剪贴板。
- 复制验收：从 DOCX 全选复制，剪贴板写入 HTML；Word 粘贴读回文本正确（`t.docx`：`BUNDLE TEXT`，12 pt）。
- PDF 视图：页面渲染、跨页拉选（`Selection`/`Span`）、Ctrl+C 复制纯文本；加密 PDF 在 M0 报错，不询问密码。

## M1 已做

- SQLite schema v1：`papers`、`documents`、`segments`、`attachments`、`pages`、`question_blocks`、`numbering_profiles`、`paper_fts`（FTS5）与索引；迁移用 `PRAGMA user_version`。
- 多库：`Library::open(root)` 打开或创建库；`libraries.json` 记最近库与上次打开的库；窗口可打开/切换/关闭。
- 导入：多选 DOCX/DOC/PDF；按文件名去角色后缀分组（试卷/答案/听力/答题卡等）；每份文件建 document、页记录、缩略图与一个大分段；同一内容只存一份 blob。
- 缩略图：LOK 画页、MuPDF 渲染页，PNG 存 `thumbs/<document_id>/<page>.png`。
- 试卷列表与详情：显示标题、年级/科目、文件列表；点文件打开只读视图，Word 按该 document 的分段页区间设置页面窗口。
- 元数据编辑：标题、年级、科目、考试时间、备注；保存后写库并刷新全文索引。
- 搜索：试卷标题/备注的 FTS 搜索框，输入即筛。
- 筛选：年级、科目、学年、学期四个下拉，选项来自库内已有的值；筛掉选中项时清空详情。
- 附件：音频（mp3/wav/m4a/ogg/flac/aac）记为听力，其余文件记为附件，只存 blob、不切页。
- 查看器工具条：返回、复制、复制文本、复制图片（Word 三种模式，PDF 复制文本）。
- 导入测试：真实 DOCX + PDF 归为一张试卷，2 个 document、2 个分段、缩略图落盘；只有答案、没有试卷文件的组会被拒绝并整组删除。

## M2 已做

- DOCX 解析：`word/document.xml` 的段落、表格、样式、缩进、字号、加粗、居中；`word/styles.xml` 继承；`word/numbering.xml` 的自动编号（decimal、中文数字、字母、罗马数字、带圈数字）。
- 题号样式识别 8 类：`cn_num`、`cn_part`、`arabic_dot`、`arabic_ideo`、`arabic_paren`、`paren_arabic`、`circled`、`roman`、`di_ti`，并排除年份、小数、选项、分值、页码。
- 层级推断：自动编号 `ilvl`、标题样式优先；否则按缩进/字号/加粗/出现次数排序；顺序异常交换。
- 映射卡片：每种样式可选第 1/2/3 层或忽略，目标层 1/2/3；可保存为模板规则，同签名自动套用。
- LOK 定位：对题号后的正文前缀做 `find.run`（Find All），按文档顺序取命中；失败依次缩短前缀/取关键词。
- 块生成：父子关系、跨页矩形、`bbox_json`、置信度；默认切到第 2 层。
- 自动结果是 `proposed`，试卷 `segmentation_status='proposed'`。

## M3 已做

- 确认全部、单块确认；确认后 `status='confirmed'`、`confirmed_revision=revision`。
- 单块删除、升/降层级、分割（按中点或页边界）、合并下一同层块、改题号/标题。
- 确认后修改置 `edited_after_confirm=1`，不强制重新确认。
- 撤销/重做（整组块快照恢复）。
- 重新切题目前替换该文档全部块；保留已确认块的重切尚未做。
- 模板规则保存与按签名复用。

## M4 已做

- PDF 文字行解析：按 MuPDF 的 `Char.line` 组行，复用同一套样式识别、层级推断与块生成；PDF 锚点直接来自行矩形。
- PDF 页面窗口：查看分段时只显示该段页区间。
- 导出：每张试卷导出 zip，含原始文件、附件与 `paper.json`（元数据、分段、块）。
- 分页指纹：导入时按页尺寸计算 SHA-256，存 `documents.fingerprint`。

## 仍未做

- 拖动色块边界、空白处拖框新增题目、按行分割（当前分割在中点/页边界）。
- 扫描件无文本层的手动画框与 OCR。
- 重切时保留已确认块、冲突提示。
- 缩略图侧栏、按试卷/答案/听力分标签页。
- 安装包：按 2026-12-08 的决定，暂不改 `packaging/apps.tsv`、图标与 README；因此 ely-bank 还没有安装包。
- 复制“本页为图片”未做；Word 已支持富文本/纯文本/图片，PDF 支持文本。
- PDF 的完整 ElyPDF 视图（批注、表单、搜索等）；当前只保留打开、拉选、复制。

## 多数据库

2026-12-08 用户定：数据库可能在移动硬盘，应用要能打开数据库，也就是支持多个数据库。

- 一个库是一个 `Library/` 文件夹：`library.db`、`blobs/`、`thumbs/`、`text/` 都在库根下，随库移动；不写死应用数据目录。
- 应用记住最近打开的库，提供打开/切换入口；设置里记录上次的库。
- SQLite：打开时探测 WAL；移动盘或网络盘不支持共享内存时退回 `DELETE`/`TRUNCATE` 并如实提示，不静默降级。
- 同一库多进程打开：文件锁或 `busy_timeout`，冲突时提示。
- 迁移按库执行，版本号存在库内。

## 数据模型

按提示词 §5 的 DDL：`papers` 是聚合根，`documents`、`segments`、`attachments`、`pages`、`question_blocks`、`numbering_profiles` 挂在下面；`bbox_json` 用 pt、原点左上。schema v1 已建全部表，先落库与 blob，不建题目内容表。

## 限制（如实）

- LOK 的 HTML 不是 Word 原生剪贴板格式；复杂版式（文本框、公式、页眉页脚等）可能丢失或变图片。
- 本版 LOK 不返回 RTF；Word 粘贴优先 HTML。
- PDF M0 视图是简化版，不保证与 ElyPDF 的选区/缩放体验一致；加密 PDF 不支持。
- 扫描件无文本层，不能选择复制；自动切题与 OCR 后续再说。
- 导入按文件名分组，只覆盖常见角色后缀；不按首屏标题相似度提示。
- 自动编号只覆盖常见 numFmt；解析不了的用顺序号并降低置信度。
- 题首在文本框/浮动对象里时 LOK 可能搜不到，需要手工修正。
- 双栏 x 范围按单栏处理。
- 置信度目前由搜索命中决定，尚未把缩进/字号/父块等全部计入。
- FTS5 用 `unicode61`，中文按整段成一词，中文子串搜索会漏；后续换 trigram 或另建分词。
- LOK 内核当前复用官方安装包的同版本构建；若要求完全从源码构建，需另跑 `scripts/build-libreoffice.sh`（数小时）。
