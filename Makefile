.PHONY: build build-small check lint clean

OUT ?= ./proxik

build:
	blood build --release --opt 3 --lto full -o $(OUT)

build-small:
	blood build --release --opt z --lto full -o $(OUT)

check:
	blood check

lint:
	blood lint

clean:
	rm -f $(OUT)
