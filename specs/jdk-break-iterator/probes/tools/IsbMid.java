// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.*; import java.util.*;
public class IsbMid { public static void main(String[] a){
  String[] ss={"a\uD835\uDC00b","\uD835\uDC00bc","ab\uD835\uDC00","x \uD835\uDC00y"};
  for(String s:ss){ StringBuilder o=new StringBuilder();
    for(int i=0;i<=s.length();i++){ BreakIterator w=BreakIterator.getWordInstance(Locale.ROOT); w.setText(s); boolean r=w.isBoundary(i); o.append(i+":"+(r?"T":"F")+"/"+w.current()+" ");
      BreakIterator f=BreakIterator.getWordInstance(Locale.ROOT); f.setText(s); o.append("fol="+f.following(i)+" | ");}
    BreakIterator w=BreakIterator.getWordInstance(Locale.ROOT); w.setText(s); StringBuilder fb=new StringBuilder();
    for(int p=w.first();p!=-1;p=w.next()) fb.append(p+",");
    System.out.println(s.replace("\uD835\uDC00","<1D400>")+"  FB="+fb+"  "+o);
  }}}
