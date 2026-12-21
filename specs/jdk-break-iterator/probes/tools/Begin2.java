// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.*; import java.util.*;
public class Begin2 {
  public static void main(String[] a){
    String alpha=a[1]; Random r=new Random(7); int bad=0, tot=0;
    for(int it=0;it<20000;it++){
      StringBuilder sb=new StringBuilder(); int n=1+r.nextInt(10);
      for(int k=0;k<n;k++) sb.append(alpha.charAt(r.nextInt(alpha.length())));
      String body=sb.toString(); StringBuilder pre=new StringBuilder(), post=new StringBuilder();
      int pb=r.nextInt(4), pe=r.nextInt(4);
      for(int k=0;k<pb;k++) pre.append(alpha.charAt(r.nextInt(alpha.length())));
      for(int k=0;k<pe;k++) post.append(alpha.charAt(r.nextInt(alpha.length())));
      String full=pre+body+post; int b=pb, e=pb+body.length();
      for(int i=0;i<=body.length();i++){
        for(int op=0;op<3;op++){
          BreakIterator x=a[0].equals("S")?BreakIterator.getSentenceInstance(Locale.ROOT):BreakIterator.getWordInstance(Locale.ROOT);
          BreakIterator y=(BreakIterator)x.clone();
          x.setText(body); y.setText(new StringCharacterIterator(full,b,e,b));
          String rx,ry;
          if(op==0){int u=x.following(i), v=y.following(i+b); rx=u+"/"+x.current(); ry=(v<0?v:v-b)+"/"+(y.current()-b);}
          else if(op==1){int u=x.preceding(i), v=y.preceding(i+b); rx=u+"/"+x.current(); ry=(v<0?v:v-b)+"/"+(y.current()-b);}
          else {rx=x.isBoundary(i)+"/"+x.current(); ry=y.isBoundary(i+b)+"/"+(y.current()-b);}
          tot++; if(!rx.equals(ry)){bad++; if(bad<10) System.out.println(full+" b="+b+" e="+e+" op"+op+" i="+i+" "+rx+" vs "+ry);}
        }
      }
    }
    System.out.println("tot="+tot+" bad="+bad);
  }
}
