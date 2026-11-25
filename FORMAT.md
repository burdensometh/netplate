# Netplate archive format

Integers in fixed width fields are little endian. A variable integer encodes seven data bits per byte from least significant to most, setting bit 7 on continuation bytes. Encodings are canonical. A string is a variable length followed by UTF-8. Fingerprints use FNV-1a 64-bit over the indicated bytes for consistency checking.

The 24-byte archive header starts with NPAR, version, reserved bytes, serial and a fingerprint of its first 16 bytes. Each frame starts with NPBL, kind, version, reserved flags, frame index, payload length and payload fingerprint. The frame header is 24 bytes. Frame indices start at zero and follow physical order. The terminal directory frame index is the number of ordinary frames.

Ordinary kinds are dictionary (1), reporter registry (2), port inventory (3), observations (4) and explicitly omitted port spans (5). Directory is kind 6. Directory rows cover the ordinary frame extent without gaps. Its rows identify kind, whether there is a port extent, epoch and owner symbol, absolute offset and length, row count, inclusive source port extent and fingerprint. Dictionary frames use owner zero, and the reporter registry uses epoch and owner zero. For incoming observation queries, the directory extent describes the source side.

The 32-byte NPFT footer stores the terminal directory offset and length, ordinary frame count, terminal fingerprint and the low 32 bits of the fingerprint of its first 28 bytes. Directory and footer are written after ordinary frames. The reader obtains the final footer, validates the directory, then verifies each requested frame independently.

An observation's witness is the frame index, the byte offset where its encoded row begins and the zero-based slot among decoded observation rows. The absolute byte offset can change across format or layout revisions. Stored directions originate at the selected frame owner. For V2 the source port is the sum of its delta and the preceding row's source port, starting from zero for each frame. A V1 observation stores the port directly. Cost presence is a separate marker in both versions.

