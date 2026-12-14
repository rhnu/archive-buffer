about = Extract nested ZIP, RAR, 7z, TAR and compressed streams such as Zstandard and LZ4 in memory, preserving the directory structure of the final files.
input = Input file or first volume. ZIP, RAR and 7z may have a media prefix. Keep the .br, .brotli or .tbr extension for raw Brotli.
volume = Append an outer archive volume in its original physical order. Can be specified more than once.
password = Try this password first for encrypted archives.
output = Output directory for the final files. Defaults to the input path with .unpacked appended.
trim-memory = Try to trim other processes' working sets in this logon session before setting the memory limit. Apps may briefly slow down when accessing memory again.
display = Output style. auto detects terminals and CI, progress shows human-readable progress, and plain writes line-oriented logs.

trim-process = Trimming the working set of process { $pid }
display-trim = Memory trim
display-trim-results = Processes trimmed { $trimmed }, skipped { $skipped }, available RAM { $before } → { $after }
display-trim-warning = Trim warning
setup-memory-limit = Setting the Windows process memory limit
extraction-started = Extracting
read-outer-volumes = Layer 1: reading the input file and outer volumes
extract-to-directory = Layer { $layer }: extracting to { $path }
extraction-complete = Extracted
display-limit = Memory limit
display-layer = Layer { $layer }
display-entries = Entries { $count }
display-results = Files { $files }  Directories { $dirs }  Total { $size }
display-destination = Destination
display-elapsed = Elapsed
display-peak = Peak memory
display-warning = Warning
display-error = Extraction failed
progress-scanning = Scanning
progress-opening = Opening
progress-listing = Reading entries
progress-decoding = Decoding
progress-writing = Writing
progress-remaining = ETA { $time }
memory-exhausted = Out of memory: process limit { $limit } MiB, committed { $committed } MiB, available for growth { $available } MiB

input-ended = Input was required, but standard input ended
password-prompt = Password for { $name } at layer { $layer }:{" "}
password-retry = Layer { $layer }, { $name }: { $error }. You can enter another password.
password-read-failed = Could not read a new password: { $error }
volume-order-instructions = These files may be renamed volumes. Enter all their numbers in the original volume order, or enter 0 to extract the files as they are.
volume-order-entry = { $index }  { $path }  ({ $size })
volume-order-prompt = Volume order (for example, 1 3 2):{" "}
volume-order-invalid = Enter each number from 1 to { $count } exactly once.

volume-set-missing-member = The volume set is missing { $name }
volume-set-duplicate-member = The volume set contains more than one copy of { $name }
volume-set-missing-final-member = The volume set is missing its final volume { $name }
volume-read-directory = Reading volume directory { $path }
volume-read-directory-entry = Reading an entry in volume directory { $path }
volume-open-input = Opening input file { $path }
volume-input-needs-file-name = The input path must include a file name
volume-none-available = No volumes are available
volume-independent-archives = The supplied files contain multiple independent archives
volume-zip-first-member-required = The first supplied volume must be the first ZIP volume
volume-zip-missing-valid-final-member = The ZIP volume set is missing a valid final volume { $name }
volume-zip-missing-member-with-count = Missing ZIP volume { $name }. Declared volume count: { $expected }, supplied: { $provided }
volume-zip-count-mismatch = ZIP volume count mismatch. Declared: { $expected }, supplied: { $provided }
volume-rar-order-mismatch = Missing or out-of-order RAR volume { $name }. Item { $position } is volume { $actual }
volume-7z-missing-member-with-length = Missing 7z volume { $name }. The archive declares at least { $expected } bytes, and { $provided } bytes were supplied
volume-7z-incomplete = The 7z volumes are incomplete. The archive declares at least { $expected } bytes, and { $provided } bytes were supplied
volume-inspect-member = Inspecting volume { $name }
volume-rar-main-header-out-of-range = The RAR main header offset is out of range

layer-context = Layer { $layer }: { $name }
layer-no-extractable-archive = No supported archive or compressed stream was found
layer-entry-needs-file-name = The inner archive entry has no file name
layer-stream-after-releasing-cache = Released the full entry cache and switched to streaming inspection
layer-missing-entry-survey = No inspection result was received for the selected entry
layer-candidate-offset-outside-entry = The archive candidate starts beyond the end of the entry
layer-retain-inner-entry = Retaining { $bytes } bytes for inner entry { $path }
layer-missing-entry-data = No data was received for the selected entry
layer-candidate-slices-length-overflow = The combined size of the candidate parts is too large
layer-volumes-length-overflow = The combined size of the volumes is too large
layer-retain-inner-volumes = Retaining the inner volumes
layer-missing-candidate-volume-data = Data is missing for a candidate volume
layer-volume-set-not-opened = Could not open the specified volumes as a supported archive or compressed stream

location-candidate-offset-outside-input = The archive candidate starts beyond the end of the input
location-candidate-open-failed = Could not open candidate archive data in { $name }
input-ambiguous-volume-name = Ambiguous volume name: { $name }

capture-item-failed = Failed to extract item { $index } ({ $result })
capture-size-mismatch = The archive directory lists { $expected } bytes for { $path }, but extraction produced { $actual } bytes
capture-directory-missing-entry = The archive directory is missing item { $index }
capture-entry-not-file = Item { $path } is not a regular file
capture-decoded-length-overflow = The extracted length exceeds the u64 range
capture-no-current-item = 7-Zip did not specify the current item
capture-memory-output-not-open = 7-Zip did not open the in-memory output
capture-range-exceeds-actual-length = Item { $path } has an actual length of { $actual } bytes, shorter than the requested range end { $end }
capture-duplicate-entry-data = 7-Zip delivered the data for item { $index } more than once

extract-entry-data-missing = 7-Zip did not deliver the data for item { $entry }

inspect-retry-without-cache = Retrying inspection after releasing cached items
inspect-stream-volume-parts = Volume parts exceed available memory. Switching to streaming inspection.
inspect-cache-missing-part = The cache is missing volume part { $index }
inspect-total-length-overflow = The total length of the required items exceeds the u64 range
inspect-range-overflow = The requested item range exceeds the u64 range
inspect-range-exceeds-declared-length = The archive directory lists a length of { $expected } bytes for item { $path }, shorter than the requested range end { $end }
inspect-incomplete-range = 7-Zip did not finish extracting the requested range of item { $index }
inspect-continue-without-cache = Continuing streaming inspection after releasing cached items
inspect-cache-budget-reached = Reached the memory limit for caching this inspection batch
inspect-no-current-item = 7-Zip did not specify the current item for inspection
inspect-entry-indices-not-ascending = Item indices must be in strictly ascending order for inspection
inspect-unrequested-entry = 7-Zip returned unrequested item { $index }
inspect-duplicate-entry-result = 7-Zip delivered the inspection result for item { $index } more than once
inspect-incomplete-entry = 7-Zip did not finish inspecting item { $index }

output-open-directory = Opening output directory { $path }
output-write-progress = Writing to { $path } (completed { $files } files, { $bytes } bytes, and { $dirs } archive directory entries)
output-special-entry = Item { $path } is a link, reparse point, or special file
output-check-entry = Validating output item { $path }
output-parent-not-prepared = The parent directory was not prepared
output-create-directory = Creating archive output directory { $path }
output-entry-missing-path = Item { $index } has no output path for a regular file
output-incomplete-file = 7-Zip did not finish extracting the current file
output-duplicate-entry = 7-Zip delivered already completed item { $path } again
output-no-current-entry = 7-Zip did not specify the current output item
output-current-entry-not-open = 7-Zip did not open the current output item
output-total-length-overflow = The total output length exceeds the u64 range
output-target-not-prepared = The output target was not prepared
output-write-file = Writing { $path }
output-create-file = Creating output file { $path }
output-verify-file = Verifying output file { $path }
output-file-context-with-cleanup-error = { $context }. Failed to delete the incomplete file ({ $error })
output-invalid-archive-path = The archive path contains an invalid Windows name, alias, or path separator
output-destination-no-root = The destination has no volume root
output-delete-incomplete-file-failed = Failed to delete the incomplete output file
output-handle-missing = Windows did not return an output handle
output-directory-reparse-point = The output directory contains a Windows reparse point
output-path-not-directory = The output path is not a directory
output-directory-name-changed = The normalized name of the output directory changed while being read
output-directory-name-alias = The actual output directory name differs from the item name (Windows name alias)
output-invalid-windows-path = Invalid Windows output path

# 7-Zip engine
engine-operation-create-handler = create archive handler
engine-operation-open-archive = open archive
engine-operation-extract-items = extract archive items
engine-operation-read-property = read archive property
engine-operation-load-library = load 7-Zip library
engine-operation-measure-input = measure archive input
engine-operation-rewind-input = rewind archive input
engine-operation-read-signature = read archive signature
engine-operation-count-items = count archive items
engine-operation-list-items = list archive items
engine-operation-arrange-indices = arrange archive indices

engine-reason-format-mismatch = archive format did not match
engine-reason-password-required = archive requires a password
engine-reason-wrong-password = archive password was rejected
engine-reason-missing-volume = archive volume is missing
engine-reason-corrupt = archive is corrupt or incomplete
engine-reason-resource = 7-Zip ran out of resources
engine-reason-io = I/O failed
engine-reason-unsupported = archive feature is unsupported
engine-reason-engine = 7-Zip engine failed

engine-error = { $operation }: { $reason }
engine-error-detail = : { $detail }
engine-item-property = (property { $property } of item { $index })
engine-archive-property = (archive property { $property })
engine-format-flags = { $format }, flags { $flags }
engine-item-index-outside-archive = item index is outside the archive
engine-item-unfinished = 7-Zip did not complete item { $index }
engine-items-incomplete = 7-Zip processed { $seen } of { $requested } requested items
engine-archive-item-result = 7-Zip reported { $result } for index { $index } (type { $index_type })

engine-item-ok = success
engine-item-unsupported-method = unsupported compression method
engine-item-data-error = data error
engine-item-crc-error = CRC error
engine-item-unavailable = item unavailable
engine-item-unexpected-end = unexpected end of data
engine-item-data-after-end = data after the end of the archive
engine-item-not-archive = not an archive
engine-item-headers-error = archive header error
engine-item-wrong-password = wrong password
engine-item-unknown = unknown status { $code }

engine-dll-path-contains-nul = NUL in DLL path
engine-callback-panicked = a 7-Zip callback panicked
engine-callback-invalid-read-count = reader returned an invalid byte count
engine-callback-previous-item-unfinished = 7-Zip started a new item before completing the last item
engine-callback-inactive-item = 7-Zip wrote to an inactive item
engine-callback-cannot-write-extracted-bytes = could not write extracted bytes
engine-callback-invalid-write-count = writer returned an invalid byte count

# Process memory budget
budget-startup-headroom = startup commit limit of { $ceiling } bytes leaves insufficient headroom above the current { $current } bytes
budget-limit-lock-poisoned = process memory limit lock was poisoned
budget-insufficient-growth = operation requires { $additional } more bytes of commit with { $available } bytes available

budget-is-process-in-job-failed = IsProcessInJob failed
budget-create-job-object-failed = CreateJobObjectW failed
budget-attach-to-existing-job-failed = AssignProcessToJobObject (attaching the memory limit to the existing job hierarchy) failed
budget-attach-process-limit-failed = AssignProcessToJobObject (attaching the process memory limit) failed
budget-get-global-memory-status-failed = GlobalMemoryStatusEx failed
budget-get-performance-info-failed = GetPerformanceInfo failed
budget-get-process-memory-info-failed = GetProcessMemoryInfo failed
budget-query-existing-job-limits-failed = QueryInformationJobObject (existing memory limits) failed
budget-set-process-limit-failed = SetInformationJobObject (process commit limit) failed

# Archive input
source-combined-volume-length-overflow = combined volume length exceeds u64
source-range-outside-length = range exceeds source length
source-early-eof = source file ended before its recorded length
source-invalid-seek = invalid source seek
source-length-overflow = source length exceeds u64
