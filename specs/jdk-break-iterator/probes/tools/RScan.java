// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.*; import java.util.*; import java.nio.file.*;
// Reverse-sensitive per-code-point scan. For each code point X and each template (class letters with one 'X'),
// build the text from class representatives, call preceding(len) on a fresh iterator over a logging CharacterIterator,
// and record: lowest index read backwards (as code point index), whether the start was hit, and the result (code point index).
// Output: ranges of code points with identical signature.
public class RScan {
  static class Spy implements CharacterIterator {
    final StringCharacterIterator d; int minPrev=Integer.MAX_VALUE; boolean done=false;
    Spy(String s){ d=new StringCharacterIterator(s); }
    public char first(){return d.first();} public char last(){return d.last();} public char current(){return d.current();}
    public char next(){return d.next();}
    public char previous(){ char c=d.previous(); if(c==DONE) done=true; else minPrev=Math.min(minPrev,d.getIndex()); return c; }
    public char setIndex(int p){return d.setIndex(p);} public int getBeginIndex(){return d.getBeginIndex();}
    public int getEndIndex(){return d.getEndIndex();} public int getIndex(){return d.getIndex();} public Object clone(){return this;}
  }
  static String cpi(String s,int off){ if(off<0) return "-"; if(off>0&&off<s.length()&&Character.isLowSurrogate(s.charAt(off))&&Character.isHighSurrogate(s.charAt(off-1))) return s.codePointCount(0,off)+"~"; return ""+s.codePointCount(0,off); }
  public static void main(String[] a) throws Exception {
    Map<Character,Integer> rep=new HashMap<>();
    for(String kv:a[0].split(",")){String[] p=kv.split("=");rep.put(p[0].charAt(0),Integer.parseInt(p[1],16));}
    List<String> tpl=new ArrayList<>(); for(String l:Files.readAllLines(Path.of(a[1]))) if(!l.isBlank()) tpl.add(l.trim());
    int lo=a.length>2?Integer.parseInt(a[2],16):0, hi=a.length>3?Integer.parseInt(a[3],16):0x10FFFF;
    BreakIterator proto=BreakIterator.getSentenceInstance(Locale.ROOT);
    String[][] parts=new String[tpl.size()][2];
    for(int t=0;t<tpl.size();t++){ String w=tpl.get(t); int k=w.indexOf('X'); StringBuilder p=new StringBuilder(), q=new StringBuilder();
      for(char ch:w.substring(0,k).toCharArray()) p.appendCodePoint(rep.get(ch)); for(char ch:w.substring(k+1).toCharArray()) q.appendCodePoint(rep.get(ch));
      parts[t][0]=p.toString(); parts[t][1]=q.toString(); }
    Map<String,Integer> ids=new LinkedHashMap<>(); StringBuilder ranges=new StringBuilder(); int start=lo; String prev=null;
    for(int cp=lo;cp<=hi+1;cp++){
      String sig;
      if(cp==hi+1) sig="END"; else if(cp>=0xD800&&cp<=0xDFFF) sig="SURR"; else {
        String c=new String(Character.toChars(cp)); StringBuilder sb=new StringBuilder();
        for(int t=0;t<parts.length;t++){ String s=parts[t][0]+c+parts[t][1]; Spy sp=new Spy(s); BreakIterator bi=(BreakIterator)proto.clone(); bi.setText(sp);
          int pre=bi.preceding(s.length()); sb.append(sp.done?"D":cpi(s,sp.minPrev)).append('/').append(cpi(s,pre)).append(' '); }
        sig=sb.toString(); }
      if(!sig.equals(prev)){ if(prev!=null) ranges.append(String.format("%04X..%04X\t%d%n",start,cp-1,ids.computeIfAbsent(prev,k->ids.size()))); start=cp; prev=sig; }
    }
    System.out.println("# templates: "+tpl);
    for(var e:ids.entrySet()) System.out.println("SIG\t"+e.getValue()+"\t"+e.getKey());
    System.out.print(ranges);
  }
}
