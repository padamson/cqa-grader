# exit 0: every question passed or was allowed; 1: one was not; 2: unusable input
cqa-grader grade --benchmark wine-benchmark.ttl --trace trace.json
cqa-grader grade --benchmark wine-benchmark.ttl --trace trace.json \
  --allow unanswered
cqa-grader grade --benchmark wine-benchmark.ttl --trace trace.json \
  --format json --report report.json
