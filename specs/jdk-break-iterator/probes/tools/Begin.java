// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.*; import java.util.*;
public class Begin {
  static void run(String kind, String s, int b, int e){
    BreakIterator bi = kind.equals("S")?BreakIterator.getSentenceInstance(Locale.ROOT):BreakIterator.getWordInstance(Locale.ROOT);
    bi.setText(new StringCharacterIterator(s,b,e,b));
    StringBuilder o=new StringBuilder(kind+" begin="+b+" end="+e+" text="+s.substring(b,e).replace("\n","\\n")+"\n  fwd:");
    for(int p=bi.first();p!=BreakIterator.DONE;p=bi.next()) o.append(" "+p);
    o.append("\n  last="+bi.last()+" rev:");
    for(int p=bi.last();p!=BreakIterator.DONE;p=bi.previous()) o.append(" "+p);
    o.append("\n  first()="+bi.first()+" current="+bi.current());
    for(int i=b-1;i<=e+1;i++){
      String f,pr,ib;
      try{BreakIterator c=(BreakIterator)bi.clone(); c.setText(new StringCharacterIterator(s,b,e,b)); f=""+c.following(i)+"/"+c.current();}catch(Exception x){f=x.getClass().getSimpleName();}
      try{BreakIterator c=(BreakIterator)bi.clone(); c.setText(new StringCharacterIterator(s,b,e,b)); pr=""+c.preceding(i)+"/"+c.current();}catch(Exception x){pr=x.getClass().getSimpleName();}
      try{BreakIterator c=(BreakIterator)bi.clone(); c.setText(new StringCharacterIterator(s,b,e,b)); ib=""+c.isBoundary(i)+"/"+c.current();}catch(Exception x){ib=x.getClass().getSimpleName();}
      o.append("\n  i="+i+" following="+f+" preceding="+pr+" isBoundary="+ib);
    }
    System.out.println(o);
  }
  public static void main(String[] a){
    run("S","xxHello. World. Bye.yy",2,20);
    run("S","Hello. World.",0,13);
    run("W","xxcan't stop!yy",2,13);
    run("W","--a b--",2,5);
    run("S","",0,0);
    run("W","",0,0);
    run("S","ab   ",2,5);
    run("W","ab   ",2,5);
  }
}
