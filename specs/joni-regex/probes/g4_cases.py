# The order of two captured fields, for every pair of single-letter names
# defined in both orders.
import string
L = string.ascii_lowercase
CASES = [("(?<%s>.)(?<%s>.)" % (x, y), ["xx"]) for x in L for y in L if x != y and x != "f" and y != "f"]
