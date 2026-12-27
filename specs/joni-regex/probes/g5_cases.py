# The order of the values of one field captured under different group names.
CASES = [
 ("(?<A:v>.)(?<B:v>.)", ["xy"]), ("(?<B:v>.)(?<A:v>.)", ["xy"]),
 ("(?<WORD:v>.)(?<INT:v>.)", ["xy"]), ("(?<INT:v>.)(?<WORD:v>.)", ["xy"]),
 ("%{WORD:v} %{INT:v}", ["x 1"]), ("%{INT:v} %{WORD:v}", ["1 x"]), ("%{WORD:v} %{INT:v} %{WORD:v}", ["x 1 y"]),
 ("(?<a:v>.)(?<b:v>.)(?<c:v>.)(?<d:v>.)(?<e:v>.)(?<p:v>.)(?<q:v>.)", ["1234567"]),
 ("(?<p:v>.)(?<e:v>.)(?<d:v>.)(?<c:v>.)(?<b:v>.)(?<a:v>.)(?<q:v>.)", ["1234567"]),
 ("(?<NUMBER:v>.)(?<IP:v>.)(?<HOSTNAME:v>.)(?<DATA:v>.)(?<GREEDYDATA:v>.)(?<WORD:v>.)(?<NOTSPACE:v>.)", ["1234567"]),
 ("(?<WORD:v>.)(?<NOTSPACE:v>.)(?<GREEDYDATA:v>.)(?<DATA:v>.)(?<HOSTNAME:v>.)(?<IP:v>.)(?<NUMBER:v>.)", ["1234567"]),
]
