# Parse the one canonical statistics schema used by setup and finalization.
# jq numbers are exact for the integer range below. Reject malformed counters
# rather than interpreting missing backend errors as zero.
def counter:
    if type == "number" and . >= 0 and . <= 9007199254740991 and . == floor
    then .
    else error("invalid sccache counter")
    end;
def counts:
    if . == null then 0
    elif type == "object" and ((.counts | type) == "object")
    then ([.counts[] | counter] | add // 0 | counter)
    else error("invalid sccache count map")
    end;
def snapshot:
    .stats as $s |
    if ($s | type) != "object" then error("missing sccache statistics") else
    {
        read: ($s.cache_read_errors | counter),
        write: ($s.cache_write_errors | counter),
        hits: ($s.cache_hits | counts),
        misses: ($s.cache_misses | counts),
        requests: (($s.compile_requests // 0) | counter)
    } end;
if length != $expected then error("incorrect number of statistics records")
else
    map(snapshot) |
    reduce .[] as $s ({read:0,write:0,hits:0,misses:0,requests:0};
        .read += $s.read | .write += $s.write |
        .hits += $s.hits | .misses += $s.misses | .requests += $s.requests) |
    [.read, .write, .misses, .hits, .requests] | map(counter) | @tsv
end
