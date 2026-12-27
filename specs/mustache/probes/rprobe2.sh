H=127.0.0.1:$1
r() { echo "## $1"; curl -s -XPOST "$H/_render/template$2" -H 'Content-Type: application/json' -d "$1"; echo; }
q() { r "{\"source\":\"{\\\"query\\\":{\\\"term\\\":{\\\"f\\\":{\\\"value\\\":\\\"$1\\\"}}}}\",\"params\":$2}"; }
q '{{.}}' '{"x":1}'
q '{{#l}}[{{.}}]{{/l}}' '{"l":[1,null,"z"]}'
q '{{#l}}[{{x}}]{{/l}}' '{"l":[1,null,"z"],"x":"X"}'
q '{{x}}' '{"x":"\u00e9\t\u0001/<\u2028\u007f"}'
q '{{x}}' '{"x":[1,{"b":2}],"y":true}'
q '{{x}}' '{"x":{"b":1,"a":2,"c":[1]}}'
q '{{x}}|{{y}}|{{z}}|{{w}}|{{v}}' '{"x":1.0,"y":12345678901234567890,"z":-0,"w":1e400,"v":0.1}'
q '{{x}}' '{"x":{"k10":1,"k2":2,"k1":3,"a":4,"Z":5,"aa":6}}'
r '{"source":"{\"query\":{\"term\":{\"f\":{\"value\":{{#toJson}}x{{/toJson}}}}}}","params":{"x":{"b":1,"a":2,"c":[1.0,"s",null,{"z":-0}],"d":1e400,"e":12345678901234567890}}}'
r '{"source":"{\"query\":{\"term\":{\"f\":{\"value\":\"{{#url}}{{x}}{{/url}}\"}}}}","params":{"x":"a\"b"}}'
r '{"source":"{\"query\":{\"term\":{\"f\":{\"value\":\"{{x}}\"}}}}","params":{"x":"a\"b"}}' '?pretty'
r '{"source":"{\"size\":1}","params":{"x":1},"params":{"y":2}}'
