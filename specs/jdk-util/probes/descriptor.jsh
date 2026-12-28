/open prelude.jsh
import java.nio.file.*;
// Loads every plugin-descriptor.properties shipped in the 9.6.0 distribution and compares the result with a
// naive reading (skip lines that are empty or start with '#', split each other line at its first '=').
h("## shipped descriptors: Properties.load vs naive first-'=' split");
{ Path root = Paths.get("G:/Proj/CellZorg/sources/es-dist/elasticsearch-9.6.0");
  List<Path> files; try (var s = Files.walk(root)) { files = s.filter(f -> f.getFileName().toString().equals("plugin-descriptor.properties") || f.getFileName().toString().equals("stable-plugin-descriptor.properties")).sorted().toList(); }
  int same = 0; Set<String> keys = new TreeSet<>(); boolean anyCR = false, anyNonAscii = false, anyBackslash = false, anyBom = false, anyTrailingWs = false;
  for (Path f : files) { byte[] b = Files.readAllBytes(f); Properties p = new Properties(); p.load(new ByteArrayInputStream(b));
    for (byte x : b) { if (x == '\r') anyCR = true; if ((x & 0xff) > 0x7e) anyNonAscii = true; if (x == '\\') anyBackslash = true; }
    if (b.length >= 3 && (b[0] & 0xff) == 0xEF) anyBom = true;
    Map<String, String> naive = new TreeMap<>(); for (String line : new String(b, StandardCharsets.ISO_8859_1).split("\n", -1)) { if (line.isEmpty() || line.startsWith("#")) continue; int i = line.indexOf('='); naive.put(line.substring(0, i), line.substring(i + 1)); if (line.endsWith(" ") || line.endsWith("\t")) anyTrailingWs = true; }
    Map<String, String> loaded = new TreeMap<>(); for (String k : p.stringPropertyNames()) loaded.put(k, p.getProperty(k)); keys.addAll(loaded.keySet());
    if (loaded.equals(naive)) same++; else h("DIFFERS: " + root.relativize(f) + " loaded=" + loaded + " naive=" + naive); }
  h("descriptor files: " + files.size() + ", identical to the naive reading: " + same);
  h("any CR byte: " + anyCR + ", any byte > 0x7E: " + anyNonAscii + ", any backslash: " + anyBackslash + ", any BOM: " + anyBom + ", any line ending in white space: " + anyTrailingWs);
  h("keys seen: " + keys); }
/exit
