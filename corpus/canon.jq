# Rewrite `shiplint inspect` JSON in the record format of reference.sh.
["meta", "arch", .arch],
(.relations as $r
 | ("requires", "pre_depends", "recommends", "suggests", "supplements", "enhances",
    "provides", "conflicts", "obsoletes", "breaks", "replaces") as $kind
 | $r[$kind][] | ["relation", $kind, .]),
(.files[] | ["file", .path, .type, .mode, (.size // "-" | tostring), (.target // "-")]),
(.elf[] | ["elf", .path, (.size | tostring), .sha256])
| join("\t")
