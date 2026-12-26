#!/bin/sh
# Regenerates the test PKI the NetBird reader tests use (ADR-0114 §4): a root, two intermediates
# that stand for two of a public CA's issuing keys, and leaves for the stand-in host. Not secrets:
# test keys, never trusted by anything but these tests. Run in this directory.
set -e
rm -f *.pem *.srl index.txt* serial* ca.cnf
cat > ca.cnf <<CNF
[ca]
default_ca = CA
[CA]
dir = .
database = index.txt
new_certs_dir = .
serial = serial
default_md = sha256
policy = any
unique_subject = no
copy_extensions = copy
[any]
commonName = supplied
CNF
touch index.txt; echo 1000 > serial
key() { openssl ecparam -name prime256v1 -genkey -noout -out "$1"; }
key decoy-key.pem; key root-key.pem; key int-a-key.pem; key int-b-key.pem; key leaf-key.pem; key self-key.pem
openssl req -x509 -new -key root-key.pem -subj "/CN=Test Root" -days 3650 -out root.pem \
  -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign"
inter() { # name subject
  openssl req -new -key "$1-key.pem" -subj "/CN=$2" -out "$1.csr"
  printf "basicConstraints=critical,CA:TRUE,pathlen:0\nkeyUsage=critical,keyCertSign,cRLSign\n" > ext.cnf
  openssl ca -batch -config ca.cnf -cert root.pem -keyfile root-key.pem -in "$1.csr" -out "$1.pem" \
    -extfile ext.cnf -days 3000 -notext
}
inter int-a "Test Issuer A"; inter int-b "Test Issuer B"
leaf() { # file signer host days [startdate enddate]
  openssl req -new -key leaf-key.pem -subj "/CN=$3" -out leaf.csr
  printf "subjectAltName=DNS:%s\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature\nextendedKeyUsage=serverAuth\n" "$3" > ext.cnf
  if [ -n "$5" ]; then
    openssl ca -batch -config ca.cnf -cert "$2.pem" -keyfile "$2-key.pem" -in leaf.csr -out "$1.pem" -extfile ext.cnf -startdate "$5" -enddate "$6" -notext
  else
    openssl ca -batch -config ca.cnf -cert "$2.pem" -keyfile "$2-key.pem" -in leaf.csr -out "$1.pem" -extfile ext.cnf -days "$4" -notext
  fi
}
leaf leaf-a int-a nb.test 3000
leaf leaf-b int-b nb.test 3000
leaf leaf-other int-a other.test 3000
leaf leaf-root root nb.test 3000
leaf leaf-expired int-a nb.test 1 20200101000000Z 20200102000000Z
# A self-signed certificate for the same name, which no root vouches for.
openssl req -x509 -new -key self-key.pem -subj "/CN=nb.test" -days 3000 -out self.pem -addext "subjectAltName=DNS:nb.test"
# A decoy: a self-signed certificate that takes the subject of an issuer (once "Test Issuer A", once
# "Test Root") and carries a key no chain uses. A host may append it to what it sends; it must
# never make its key a key that "signed the leaf" (the director's round-2 probe).
openssl req -x509 -new -key decoy-key.pem -subj "/CN=Test Issuer A" -days 3000 -out decoy-a.pem
openssl req -x509 -new -key decoy-key.pem -subj "/CN=Test Root" -days 3000 -out decoy-root.pem
# The independent answer the tests compare to: SHA-256 of each certificate's SubjectPublicKeyInfo and
# of each leaf, as `AB:CD:...`, made by openssl and not by the reader.
colon() { awk '{ s=toupper($1); o=""; for(i=1;i<=length(s);i+=2){ o=o (i>1?":":"") substr(s,i,2) } print o }'; }
for c in root int-a int-b decoy-a; do
  openssl x509 -in $c.pem -pubkey -noout | openssl pkey -pubin -outform DER | openssl dgst -sha256 -r | cut -d' ' -f1 | colon > $c.key-fp
done
for c in leaf-a leaf-b leaf-root; do
  openssl x509 -in $c.pem -outform DER | openssl dgst -sha256 -r | cut -d' ' -f1 | colon > $c.fp
done
rm -f *.csr ext.cnf ca.cnf index.txt* serial* *.srl 1*.pem
