// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.*; import java.util.*; import java.nio.file.*;
// Word instance: per code point X and template, compare fresh-iterator following/preceding at every offset with the
// forward boundaries, and record the backward-read extent of preceding(len). Output ranges with identical signature.
public class WScan {
  static class Spy implements CharacterIterator {
    final StringCharacterIterator d; int minPrev=Integer.MAX_VALUE; boolean done=false;
    Spy(String s){ d=new StringCharacterIterator(s); }
    public char first(){return d.first();} public char last(){return d.last();} public char current(){return d.current();}
    public char next(){return d.next();}
    public char previous(){ char c=d.previous(); if(c==DONE) done=true; else minPrev=Math.min(minPrev,d.getIndex()); return c; }
    public char setIndex(int p){return d.setIndex(p);} public int getBeginIndex(){return d.getBeginIndex();}
    public int getEndIndex(){return d.getEndIndex();} public int getIndex(){return d.getIndex();} public Object clone(){return this;}
  }
  public static void main(String[] a) throws Exception {
    Map<Character,Integer> rep=new HashMap<>();
    for(String kv:a[0].split(",")){String[] p=kv.split("=");rep.put(p[0].charAt(0),Integer.parseInt(p[1],16));}
    List<String> tpl=new ArrayList<>(); for(String l:Files.readAllLines(Path.of(a[1]))) if(!l.isBlank()) tpl.add(l.trim());
    String[][] parts=new String[tpl.size()][2];
    for(int t=0;t<tpl.size();t++){ String w=tpl.get(t); int k=w.indexOf('X'); StringBuilder p=new StringBuilder(), q=new StringBuilder();
      for(char ch:w.substring(0,k).toCharArray()) p.appendCodePoint(rep.get(ch)); for(char ch:w.substring(k+1).toCharArray()) q.appendCodePoint(rep.get(ch));
      parts[t][0]=p.toString(); parts[t][1]=q.toString(); }
    BreakIterator proto=BreakIterator.getWordInstance(Locale.ROOT);
    Map<String,Integer> ids=new LinkedHashMap<>(); StringBuilder ranges=new StringBuilder(); int start=0; String prev=null; long bad=0;
    for(int cp=0;cp<=0x110000;cp++){
      String sig;
      if(cp==0x110000) sig="END"; else if(cp>=0xD800&&cp<=0xDFFF) sig="SURR"; else {
        String c=new String(Character.toChars(cp)); StringBuilder sb=new StringBuilder(); int mism=0;
        for(int t=0;t<parts.length;t++){ String s=parts[t][0]+c+parts[t][1]; int x0=parts[t][0].length(), x1=x0+c.length();
          BreakIterator bi=(BreakIterator)proto.clone(); bi.setText(s); TreeSet<Integer> fb=new TreeSet<>(); for(int p=bi.first();p!=-1;p=bi.next()) fb.add(p);
          for(int u=0;u<=s.length();u++){ if(u>x0&&u<x1) continue;
            bi=(BreakIterator)proto.clone(); bi.setText(s); int f=bi.following(u); Integer ef=fb.higher(u); if(f!=(ef==null?-1:ef)) mism++;
            bi=(BreakIterator)proto.clone(); bi.setText(s); int pr=bi.preceding(u); Integer ep=fb.lower(u); if(pr!=(ep==null?-1:ep)) mism++; }
          Spy sp=new Spy(s); bi=(BreakIterator)proto.clone(); bi.setText(sp); bi.preceding(s.length());
          int mp=sp.minPrev; String h=sp.done?"D":(mp>=x1? "a"+(mp-x1) : mp>=x0? "x" : "b"+mp);
          sb.append(h).append(' '); }
        if(mism>0){ bad++; System.out.println(String.format("MISMATCH %04X %d",cp,mism)); }
        sig=sb.toString(); }
      if(!sig.equals(prev)){ if(prev!=null) ranges.append(String.format("%04X..%04X\t%d%n",start,cp-1,ids.computeIfAbsent(prev,k->ids.size()))); start=cp; prev=sig; }
    }
    System.out.println("# codepoints with RA mismatches: "+bad);
    for(var e:ids.entrySet()) System.out.println("SIG\t"+e.getValue()+"\t"+e.getKey());
    System.out.print(ranges);
  }
}
