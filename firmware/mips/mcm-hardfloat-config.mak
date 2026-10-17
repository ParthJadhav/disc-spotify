# musl-cross-make 227df8b99103f9c59f6570babf892978e293082f; its hashes pin source archives.
TARGET = mipsel-linux-musl
OUTPUT = /stage/sdk
GCC_VER = 13.3.0
MUSL_VER = 1.2.6
BINUTILS_VER = 2.44
GCC_CONFIG += --with-arch=mips32r2 --with-float=hard --with-abi=32 --with-fp-32=64 --with-nan=2008
GCC_CONFIG += --disable-libquadmath --disable-libsanitizer --enable-languages=c,c++
COMMON_CONFIG += MAKEINFO=true
