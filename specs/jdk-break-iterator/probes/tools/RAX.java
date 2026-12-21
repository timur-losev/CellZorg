// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.*; import java.util.*; import java.nio.file.*;
// fresh-iterator random access with uniform random class members. args: S|W classfile inputfile seed
public class RAX { public static void main(String[] a) throws Exception {
  Map<Character,int[]> mem=new HashMap<>();
  for(String l:Files.readAllLines(Path.of(a[1]))){ if(l.isBlank()) continue; String[] f=l.split("\t"); List<Integer> ms=new ArrayList<>();
    for(String r:f[2].split(" ")){ if(r.isEmpty()) continue; String[] se=r.split("\\.\\."); int s=Integer.parseInt(se[0],16), e=se.length>1?Integer.parseInt(se[1],16):s; for(int c=s;c<=e;c++) ms.add(c);}
    mem.put(f[0].charAt(0), ms.stream().mapToInt(Integer::intValue).toArray()); }
  Random rnd=new Random(Long.parseLong(a[3]));
  BreakIterator proto=a[0].equals("S")?BreakIterator.getSentenceInstance(Locale.ROOT):BreakIterator.getWordInstance(Locale.ROOT);
  StringBuilder out=new StringBuilder();
  for(String w:Files.readAllLines(Path.of(a[2]))){ if(w.isEmpty()) continue;
    StringBuilder sb=new StringBuilder(), offs=new StringBuilder(), cps=new StringBuilder();
    for(char ch:w.toCharArray()){ int[] m=mem.get(ch); int cp=m[rnd.nextInt(m.length)]; offs.append(sb.length()).append(','); cps.append(String.format("%04X,",cp)); sb.appendCodePoint(cp);} 
    String s=sb.toString(); offs.append(s.length());
    StringBuilder fo=new StringBuilder(), pr=new StringBuilder(), fb=new StringBuilder();
    BreakIterator bi=(BreakIterator)proto.clone(); bi.setText(s); for(int p=bi.first();p!=-1;p=bi.next()) fb.append(p).append(',');
    for(int u=0;u<=s.length();u++){ bi=(BreakIterator)proto.clone(); bi.setText(s); fo.append(bi.following(u)).append(','); bi=(BreakIterator)proto.clone(); bi.setText(s); pr.append(bi.preceding(u)).append(','); }
    out.append(w).append('\t').append(cps).append('\t').append(offs).append('\t').append(fb).append('\t').append(fo).append('\t').append(pr).append('\n'); }
  System.out.print(out); } }
