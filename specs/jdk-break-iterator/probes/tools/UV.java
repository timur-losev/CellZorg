// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
public class UV { public static void main(String[] a){ for(String s:a){int c=Integer.parseInt(s,16); System.out.println(s+" type="+Character.getType(c)+" defined="+Character.isDefined(c)+" name="+Character.getName(c));} } }
