/open prelude.jsh
h("## malformed \\u escapes: too few hex digits, non-hex digits, \\u at end of input");
c("k=\\u");
c("k=\\u1");
c("k=\\u12");
c("k=\\u123");
c("k=\\u\n");
c("k=\\u12\n");
c("k=\\u123\r\n");
c("k=\\u12\nab");
c("k=\\u12\nabcd");
c("k=\\u12\n\n");
c("k=\\u12 ");
c("k=\\u12  ");
c("k=\\u12  x");
c("k=\\u12g4");
c("k=\\uZZZZ");
c("k=\\uG000");
c("k=\\u000G");
c("k=\\u 123");
c("k=\\u-123");
c("k=\\u+123");
c("k=\\u0x41");
c("k=\\uuu0041");
c("k=\\uu0041");
c("k=\\U0041");
c("k=\\u\\u0041");
c("k=\\u00\\u41");
c(new byte[]{'k', '=', '\\', 'u', '0', '0', (byte) 0xE9, '1'});
c(new byte[]{'k', '=', '\\', 'u', '0', '0', '4', 0x00});
h("## the same in a key, and with a continuation");
c("\\u12=v");
c("\\uZZ=v");
c("k\\u=v");
c("k\\u004=1");
c("k\\u004 1");
c("k\\u004:1");
c("k\\u0041=1");
c("k=1\\u004");
c("k=\\u12\\\n");
c("k=\\u12\\\n  3");
c("k=\\u12\\");
c("k=\\u12\\\n\n");
h("## the first malformed escape aborts the load; entries of earlier lines stay in the Properties object");
c("a=1\nb=\\uZZZZ\nc=3");
c("a=1\nb=2\\u12");
c("a=1\n\\uZZ=2\nc=3");
c("a=1\nb=x\\uq\nc=\\u12");
h("## the exception's message, toString, getCause, and load(Reader)");
{ try { new Properties().load(new ByteArrayInputStream(lat("k=\\uZZZZ"))); } catch (Throwable t) { h("stream toString\t" + t); h("stream getCause\t" + t.getCause()); h("stream class hierarchy\t" + t.getClass().getName() + " < " + t.getClass().getSuperclass().getName() + " < " + t.getClass().getSuperclass().getSuperclass().getName()); } }
{ try { new Properties().load(new StringReader("k=\\u12")); } catch (Throwable t) { h("reader \"k=\\\\u12\"\t" + exs(t)); } }
h("## null arguments and I/O errors");
{ try { new Properties().load((InputStream) null); } catch (Throwable t) { h("load((InputStream) null)\t" + exs(t)); } }
{ try { new Properties().load((Reader) null); } catch (Throwable t) { h("load((Reader) null)\t" + exs(t)); } }
{ InputStream bad = new InputStream() { int n = 0; public int read() throws IOException { if (n++ < 4) return "a=1\n".charAt(n - 1); throw new IOException("boom"); } public int read(byte[] b, int o, int l) throws IOException { if (n >= 4) throw new IOException("boom"); return super.read(b, o, Math.min(l, 4 - n)); } };
  Properties p = new Properties(); try { p.load(bad); h("stream that throws IOException(\"boom\") after 4 bytes\tno exception " + dump(p)); } catch (Throwable t) { h("stream that throws IOException(\"boom\") after 4 bytes\t" + exs(t) + "  partial=" + dump(p)); } }
{ InputStream bad = new InputStream() { public int read() throws IOException { throw new java.io.UncheckedIOException(new IOException("unchecked")); } };
  try { new Properties().load(bad); } catch (Throwable t) { h("stream whose read throws UncheckedIOException\t" + exs(t)); } }
h("## stream is left open and positioned at its end");
{ ByteArrayInputStream in = new ByteArrayInputStream(lat("a=1\nb=2")); new Properties().load(in); h("available() after load\t" + in.available()); }
h("## load() adds to an existing Properties object, it does not clear it");
{ Properties p = new Properties(); p.setProperty("x", "0"); p.setProperty("a", "0"); p.load(new ByteArrayInputStream(lat("a=1"))); h("pre-set x=0 a=0, then load \"a=1\"\t" + dump(p)); }
h("## stringPropertyNames / getProperty after a load");
{ Properties p = new Properties(); p.load(new ByteArrayInputStream(lat("=e\nk\nK=2\n\\ =sp"))); h("stringPropertyNames().size()\t" + p.stringPropertyNames().size()); h("getProperty(\"\")\t" + q(p.getProperty(""))); h("getProperty(\"k\")\t" + q(p.getProperty("k"))); h("getProperty(\"K\")\t" + q(p.getProperty("K"))); h("getProperty(\" \")\t" + q(p.getProperty(" "))); h("getProperty(\"missing\")\t" + q(p.getProperty("missing"))); h("size()\t" + p.size());
  try { p.stringPropertyNames().add("z"); } catch (Throwable t) { h("stringPropertyNames().add\t" + exs(t)); } }
summary();
/exit
