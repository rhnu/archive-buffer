about = 在内存中逐层解压 ZIP、RAR、7z、TAR 及 Zstandard、LZ4 等压缩流，按原目录写出最终文件。
input = 输入文件或第一卷。ZIP、RAR 和 7z 可带媒体前缀。原始 Brotli 流请保留 .br、.brotli 或 .tbr 后缀。
volume = 按原始物理顺序追加外层分卷，可重复指定。
password = 解压加密包时优先尝试此密码。
output = 最终文件的输出目录，默认采用输入路径加 .unpacked。
trim-memory = 计算内存上限前，尝试收缩本次登录会话中其他进程的工作集。应用再次访问内存时可能短暂变慢。
display = 输出方式。auto 根据终端和 CI 环境自动选择，progress 显示易读的进度，plain 输出逐行纯文本日志。

trim-process = 收缩进程 { $pid } 的工作集
display-trim = 内存清理
display-trim-results = 已处理 { $trimmed } 个进程，跳过 { $skipped } 个，可用物理内存 { $before } → { $after }
display-trim-warning = 清理警告
setup-memory-limit = 设置 Windows 进程内存上限
extraction-started = 开始解压
read-outer-volumes = 第 1 层：读取入口及外层分卷
extract-to-directory = 第 { $layer } 层，输出到 { $path }
extraction-complete = 解压完成
display-limit = 初始内存上限
display-layer = 第 { $layer } 层
display-entries = { $count } 个条目
display-results = { $files } 个文件，{ $dirs } 个目录，共 { $size }
display-destination = 输出目录
display-elapsed = 耗时
display-peak = 峰值内存
display-warning = 注意
display-error = 解压失败
progress-scanning = 扫描归档
progress-opening = 打开归档
progress-listing = 读取目录
progress-decoding = 解码
progress-writing = 写入
progress-remaining = 剩余约 { $time }
memory-exhausted = 内存不足：进程上限 { $limit } MiB，已提交 { $committed } MiB，可再使用 { $available } MiB

input-ended = 需要输入，标准输入已经结束
password-prompt = 第 { $layer } 层 { $name } 的密码：
password-retry = 第 { $layer } 层 { $name }：{ $error }。可重新输入密码。
password-read-failed = 无法读取新密码：{ $error }
volume-order-instructions = 当前层可能是改名的分卷。请按原始卷序列出全部编号。如需原样输出这些文件，输入 0。
volume-order-entry = { $index }  { $path }  （{ $size }）
volume-order-prompt = 卷序（例如 1 3 2）：
volume-order-invalid = 请将 1 到 { $count } 的每个编号各输入一次。

volume-set-missing-member = 分卷组缺少 { $name }
volume-set-duplicate-member = 分卷组重复提供 { $name }
volume-set-missing-final-member = 分卷组缺少末卷 { $name }
volume-read-directory = 读取分卷目录 { $path }
volume-read-directory-entry = 读取目录项 { $path }
volume-open-input = 打开输入文件 { $path }
volume-input-needs-file-name = 输入需要文件名
volume-none-available = 没有可用的分卷
volume-independent-archives = 提供的文件包含多个独立压缩包
volume-zip-first-member-required = ZIP 分卷顺序不匹配，首项需要是 ZIP 第一卷
volume-zip-missing-valid-final-member = ZIP 分卷缺少有效的末卷 { $name }
volume-zip-missing-member-with-count = ZIP 分卷缺少 { $name }，归档声明 { $expected } 卷，实际提供 { $provided } 卷
volume-zip-count-mismatch = ZIP 分卷数量不匹配，归档声明 { $expected } 卷，实际提供 { $provided } 卷
volume-rar-order-mismatch = RAR 分卷缺少或未按顺序提供 { $name }，第 { $position } 项是第 { $actual } 卷
volume-7z-missing-member-with-length = 7z 分卷缺少 { $name }，归档声明至少 { $expected } 字节，实际提供 { $provided } 字节
volume-7z-incomplete = 7z 分卷不完整，归档声明至少 { $expected } 字节，实际提供 { $provided } 字节
volume-inspect-member = 检查分卷 { $name }
volume-rar-main-header-out-of-range = RAR 主头位置超出范围

layer-context = 第 { $layer } 层 { $name }
layer-no-extractable-archive = 未找到支持的归档或压缩流
layer-entry-needs-file-name = 内层条目缺少文件名
layer-stream-after-releasing-cache = 释放整项缓存后流式预检
layer-missing-entry-survey = 未收到所选条目的预检结果
layer-candidate-offset-outside-entry = 候选起点超出条目长度
layer-retain-inner-entry = 内层 { $path } 需要保留 { $bytes } 字节
layer-missing-entry-data = 未收到所选条目的数据
layer-candidate-slices-length-overflow = 候选分片总长度过大
layer-volumes-length-overflow = 分卷总长度过大
layer-retain-inner-volumes = 保留内层分卷
layer-missing-candidate-volume-data = 缺少候选卷的数据
layer-volume-set-not-opened = 无法将指定分卷打开为支持的归档或压缩流

location-candidate-offset-outside-input = 候选起点超出输入
location-candidate-open-failed = { $name } 的候选压缩数据未能打开
input-ambiguous-volume-name = 卷名有歧义：{ $name }

capture-item-failed = 条目 { $index } 解压失败（{ $result }）
capture-size-mismatch = { $path }：目录标示 { $expected } 字节，实际解出 { $actual } 字节
capture-directory-missing-entry = 目录缺少条目 { $index }
capture-entry-not-file = 条目 { $path } 不是普通文件
capture-decoded-length-overflow = 解压后长度超出 u64 范围
capture-no-current-item = 7-Zip 未指定当前条目
capture-memory-output-not-open = 7-Zip 未打开内存输出
capture-range-exceeds-actual-length = 条目 { $path } 的实际长度 { $actual } 小于所需范围终点 { $end }
capture-duplicate-entry-data = 7-Zip 重复交付条目 { $index } 的数据

extract-entry-data-missing = 7-Zip 未交付条目 { $entry } 的数据

inspect-retry-without-cache = 释放已缓存条目后重新预检
inspect-stream-volume-parts = 分片超出可用内存，改用流式预检
inspect-cache-missing-part = 缓存缺少分片条目 { $index }
inspect-total-length-overflow = 所需条目总长度超出 u64 范围
inspect-range-overflow = 所需条目范围超出 u64 范围
inspect-range-exceeds-declared-length = 条目 { $path } 的目录长度 { $expected } 小于所需范围终点 { $end }
inspect-incomplete-range = 7-Zip 未完成条目 { $index } 的范围解压
inspect-continue-without-cache = 释放已缓存条目并继续流式预检
inspect-cache-budget-reached = 已达到本批预检缓存的内存额度
inspect-no-current-item = 7-Zip 未指定当前预检条目
inspect-entry-indices-not-ascending = 预检条目索引须严格递增
inspect-unrequested-entry = 7-Zip 返回了未请求的条目 { $index }
inspect-duplicate-entry-result = 7-Zip 重复交付条目 { $index } 的预检结果
inspect-incomplete-entry = 7-Zip 未完成条目 { $index } 的预检

output-open-directory = 打开输出目录 { $path }
output-write-progress = 写入 { $path }，已完成 { $files } 个文件（{ $bytes } 字节）、{ $dirs } 个归档目录条目
output-special-entry = 条目 { $path } 是链接、重解析点或特殊文件
output-check-entry = 检查输出条目 { $path }
output-parent-not-prepared = 父目录尚未准备
output-create-directory = 建立归档输出目录 { $path }
output-entry-missing-path = 条目 { $index } 缺少普通文件输出路径
output-incomplete-file = 7-Zip 未完成当前文件
output-duplicate-entry = 7-Zip 重复交付已完成条目 { $path }
output-no-current-entry = 7-Zip 未指定当前输出条目
output-current-entry-not-open = 7-Zip 未打开当前输出条目
output-total-length-overflow = 输出总长度超出 u64 范围
output-target-not-prepared = 文件输出目标尚未准备
output-write-file = 写入 { $path }
output-create-file = 新建输出文件 { $path }
output-verify-file = 校验输出文件 { $path }
output-file-context-with-cleanup-error = { $context }，删除未完成文件失败（{ $error }）
output-invalid-archive-path = 归档路径包含无效的 Windows 名称、别名或路径分隔符
output-destination-no-root = 输出目录缺少卷根目录
output-delete-incomplete-file-failed = 删除未完成的输出文件失败
output-handle-missing = Windows 未返回输出句柄
output-directory-reparse-point = 输出目录包含 Windows 重解析点
output-path-not-directory = 输出路径不是目录
output-directory-name-changed = 输出目录的规范名称在读取时变化
output-directory-name-alias = 实际输出目录名与条目不同（Windows 名称别名）
output-invalid-windows-path = 无效的 Windows 输出路径

# 7-Zip 引擎
engine-operation-create-handler = 创建归档处理器
engine-operation-open-archive = 打开归档
engine-operation-extract-items = 解压归档条目
engine-operation-read-property = 读取归档属性
engine-operation-load-library = 加载 7-Zip 动态库
engine-operation-measure-input = 获取归档输入长度
engine-operation-rewind-input = 将归档输入移回开头
engine-operation-read-signature = 读取归档签名
engine-operation-count-items = 获取归档条目数量
engine-operation-list-items = 列出归档条目
engine-operation-arrange-indices = 整理归档条目索引

engine-reason-format-mismatch = 归档格式不匹配
engine-reason-password-required = 归档需要密码
engine-reason-wrong-password = 归档密码被拒绝
engine-reason-missing-volume = 缺少归档分卷
engine-reason-corrupt = 归档已损坏或不完整
engine-reason-resource = 7-Zip 资源不足
engine-reason-io = I/O 失败
engine-reason-unsupported = 不支持该归档功能
engine-reason-engine = 7-Zip 引擎出错

engine-error = { $operation }：{ $reason }
engine-error-detail = ：{ $detail }
engine-item-property = （条目 { $index } 的属性 { $property }）
engine-archive-property = （归档属性 { $property }）
engine-format-flags = { $format }，标志位 { $flags }
engine-item-index-outside-archive = 条目索引超出归档范围
engine-item-unfinished = 7-Zip 未完成条目 { $index } 的处理
engine-items-incomplete = 请求处理 { $requested } 个条目，7-Zip 已处理 { $seen } 个
engine-archive-item-result = 7-Zip 报告索引 { $index }（类型 { $index_type }）的结果为{ $result }

engine-item-ok = 成功
engine-item-unsupported-method = 不支持该压缩方法
engine-item-data-error = 数据错误
engine-item-crc-error = CRC 校验错误
engine-item-unavailable = 条目不可用
engine-item-unexpected-end = 数据提前结束
engine-item-data-after-end = 归档结束后仍有数据
engine-item-not-archive = 不是归档
engine-item-headers-error = 归档头错误
engine-item-wrong-password = 密码错误
engine-item-unknown = 未知状态 { $code }

engine-dll-path-contains-nul = DLL 路径包含 NUL 字符
engine-callback-panicked = 7-Zip 回调发生 panic
engine-callback-invalid-read-count = 读取操作返回了无效的字节数
engine-callback-previous-item-unfinished = 7-Zip 在完成上一条目之前开始处理新条目
engine-callback-inactive-item = 7-Zip 向非活动条目写入了数据
engine-callback-cannot-write-extracted-bytes = 无法写入解压后的数据
engine-callback-invalid-write-count = 写入操作返回了无效的字节数

# 进程内存预算
budget-startup-headroom = 启动时的提交内存上限为 { $ceiling } 字节，当前已提交 { $current } 字节，剩余空间不足
budget-limit-lock-poisoned = 进程内存上限的互斥锁因持锁时发生 panic 而不可用
budget-insufficient-growth = 此操作还需要提交 { $additional } 字节内存，当前可提交 { $available } 字节

budget-is-process-in-job-failed = IsProcessInJob 调用失败
budget-create-job-object-failed = CreateJobObjectW 调用失败
budget-attach-to-existing-job-failed = AssignProcessToJobObject 调用失败，无法将内存限制加到现有作业层级
budget-attach-process-limit-failed = AssignProcessToJobObject 调用失败，无法为进程应用内存限制
budget-get-global-memory-status-failed = GlobalMemoryStatusEx 调用失败
budget-get-performance-info-failed = GetPerformanceInfo 调用失败
budget-get-process-memory-info-failed = GetProcessMemoryInfo 调用失败
budget-query-existing-job-limits-failed = QueryInformationJobObject 调用失败，无法查询现有内存限制
budget-set-process-limit-failed = SetInformationJobObject 调用失败，无法设置进程的提交内存上限

# 归档输入
source-combined-volume-length-overflow = 分卷的合计长度超出 u64 可表示的范围
source-range-outside-length = 指定范围超出数据源长度
source-early-eof = 数据源文件在达到记录的长度之前就已结束
source-invalid-seek = 数据源的定位位置无效
source-length-overflow = 数据源长度超出 u64 可表示的范围
