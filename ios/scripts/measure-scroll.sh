#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

device=${1:-iphone}
out_dir=${MU_SCROLL_BENCH_DIR:-"$root/build/scroll-bench"}
mkdir -p "$out_dir"
out_dir=$(cd "$out_dir" && pwd)

reports=(
    "$out_dir/scroll_back_history.json"
    "$out_dir/scroll_forward.json"
    "$out_dir/streaming_autofollow.json"
    "$out_dir/scroll_while_streaming.json"
)
rm -f "${reports[@]}"

rc=0
TEST_RUNNER_MU_SCROLL_BENCH_DIR="$out_dir" \
    "$root/scripts/uitest.sh" "$device" ScrollBenchmarkUITests || rc=$?

echo
echo "=== iOS Transcript Scroll Benchmark ($device) ==="
printf "%-24s %6s %8s %9s %9s %7s %7s %6s %6s\n" \
    "scenario" "frames" "hitch/s" "turn_p95" "turn_max" ">8ms_t" ">16ms_t" "h_chg" "jumps"
printf "%-24s %6s %8s %9s %9s %7s %7s %6s %6s\n" \
    "--------" "------" "-------" "--------" "--------" "------" "-------" "-----" "-----"

missing=0
for file in "${reports[@]}"; do
    if [[ ! -f $file ]]; then
        echo "missing report: $file" >&2
        missing=1
        continue
    fi
    jq -r '
        (if .scenario == "streaming_autofollow" then .overall else .scrolling end) as $w |
        [
            .scenario,
            $w.frames,
            $w.hitch_ms_per_s,
            $w.main_turn_p95_ms,
            $w.main_turn_max_ms,
            $w.main_turns_over_8ms,
            $w.main_turns_over_16ms,
            .jumps.content_height_changes,
            .jumps.offset_jumps
        ] | @tsv
    ' "$file" | while IFS=$'\t' read -r scen frames hitch tp95 tmax t8 t16 hchg jumps; do
        printf "%-24s %6d %8.2f %9.2f %9.2f %7d %7d %6d %6d\n" \
            "$scen" "$frames" "$hitch" "$tp95" "$tmax" "$t8" "$t16" "$hchg" "$jumps"
    done
done

echo
echo "=== Top Phases (ms total / p95 / max / count) ==="
for file in "${reports[@]}"; do
    [[ -f $file ]] || continue
    jq -r '
        (if .scenario == "streaming_autofollow" then .overall else .scrolling end) as $w |
        "\n[\(.scenario)] prepends=\(.prepends) stream_ticks=\(.stream_ticks) stream_while_scroll=\(.stream_ticks_while_scrolling) full_updates=\(.full_updates // 0) max_h_delta=\((.jumps.content_height_max_delta_pt * 100 | round) / 100)pt",
        ($w.phases | to_entries | sort_by(-.value.total_ms)[] |
            "  \(.key): total=\((.value.total_ms * 100 | round) / 100)ms p95=\((.value.p95_ms * 100 | round) / 100)ms max=\((.value.max_ms * 100 | round) / 100)ms n=\(.value.count)")
    ' "$file"
done

echo
echo "Raw JSON reports saved in: $out_dir"
if ((rc != 0)); then
    exit "$rc"
fi
exit "$missing"
