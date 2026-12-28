// Try to relate MathContext(p, m).hashCode() - p to observable per-mode values.
import java.math.*;
for (RoundingMode m : RoundingMode.values()) {
  int c = new MathContext(0, m).hashCode();
  int h = m.hashCode();
  System.out.println(m + " C=" + c + " h=" + h + " C-31h=" + (c - 31 * h) + " C^h=" + (c ^ h) + " C-h=" + (c - h) + " C-(h<<2)=" + (c - (h << 2)) + " C-31*h-961=" + (c - 31*h - 961) + " idName=" + System.identityHashCode(m.name()) + " C/h=" + ((double) c / h));
}
/exit
