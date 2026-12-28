// MathContext.hashCode(): data for black-box formula fitting.
import java.math.*;
for (RoundingMode m : RoundingMode.values()) {
  StringBuilder sb = new StringBuilder(m + " rm.hashCode=" + m.hashCode() + " ordinal=" + m.ordinal() + " name.hashCode=" + m.name().hashCode() + " :");
  for (int p : new int[]{ 0, 1, 2, 3, 7, 16, 34, 1000, Integer.MAX_VALUE }) sb.append(" p" + p + "=" + new MathContext(p, m).hashCode());
  System.out.println(sb);
}
/exit
