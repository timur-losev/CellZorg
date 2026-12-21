// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
public class GcList { public static void main(String[] a){
  java.util.Set<Integer> types=new java.util.HashSet<>(); for(String s:a) types.add(Integer.parseInt(s));
  StringBuilder sb=new StringBuilder();
  for(int cp=0;cp<0x110000;cp++){ if(types.contains(Character.getType(cp))) sb.append(String.format("%04X ",cp)); }
  System.out.println(sb.toString().trim()); } }
