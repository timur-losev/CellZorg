// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.*; import java.util.*;
public class NextN {
  public static void main(String[] a){
    String alpha=a[1]; Random r=new Random(3); int bad=0,tot=0;
    for(int it=0;it<20000;it++){
      StringBuilder sb=new StringBuilder(); int n=r.nextInt(12);
      for(int k=0;k<n;k++) sb.append(alpha.charAt(r.nextInt(alpha.length())));
      String s=sb.toString();
      BreakIterator x=a[0].equals("S")?BreakIterator.getSentenceInstance(Locale.ROOT):BreakIterator.getWordInstance(Locale.ROOT);
      BreakIterator y=(BreakIterator)x.clone();
      x.setText(s); y.setText(s);
      if(x.current()!=0){bad++; System.out.println("cur after setText "+x.current());}
      // random prefix of ops on both, then next(k) on x vs loop on y
      int start=r.nextInt(s.length()+1);
      x.following(Math.max(0,start-1)); y.following(Math.max(0,start-1));
      int k=r.nextInt(7)-3;
      int rx=x.next(k); int ry=y.current();
      if(k>0) for(int j=0;j<k;j++){ry=y.next(); if(ry==BreakIterator.DONE) break;}
      else if(k<0) for(int j=0;j<-k;j++){ry=y.previous(); if(ry==BreakIterator.DONE) break;}
      tot++; if(rx!=ry || x.current()!=y.current()){bad++; if(bad<10) System.out.println(s+" k="+k+" "+rx+"/"+x.current()+" vs "+ry+"/"+y.current());}
    }
    System.out.println("tot="+tot+" bad="+bad);
  }
}
