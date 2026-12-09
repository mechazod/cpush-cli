"""Generate conformance fixtures from the Python reference implementation."""
import io, json, os, sys, zipfile
sys.path.insert(0, sys.argv[1])
from cpserver import signing
from cpserver.hashing import package_hash_from_zip, PackageError
out = sys.argv[2]

def mk(name, files, raw=None):
    p = os.path.join(out, name)
    with zipfile.ZipFile(p, "w", zipfile.ZIP_DEFLATED) as z:
        for n, d in files.items():
            if isinstance(d, zipfile.ZipInfo):
                continue
            z.writestr(n, d)
    return p

cases = {}
def hash_case(name, files):
    p = mk(name + ".zip", files)
    with zipfile.ZipFile(p) as z:
        cases[name] = {"hash": package_hash_from_zip(z)}

hash_case("basic", {"CodePush/index.android.bundle": b"console.log(1)", "CodePush/assets/a.png": b"\x89PNG\r\n"})
hash_case("ignored", {"CodePush/b": b"1", "__MACOSX/x": b"2", ".DS_Store": b"3", "CodePush/.DS_Store": b"4", "CodePush/.codepushrelease": b"jwt"})
hash_case("unicode", {"CodePush/caf\u00e9/\u65e5\u672c.png": b"x", 'CodePush/q"uote': b"y", "CodePush/a b/c": b"z"})
hash_case("sorting", {"CodePush/B": b"1", "CodePush/a": b"2", "CodePush/_": b"3", "CodePush/Z/1": b"4", "CodePush/z": b"5"})

# unsafe packages: must be rejected
bad = {}
def bad_case(name, files):
    mk("bad_" + name + ".zip", files); bad[name] = True
bad_case("slip", {"../evil": b"x"})
bad_case("slip2", {"CodePush/../../evil": b"x"})
bad_case("abs", {"/abs": b"x"})
bad_case("drive", {"C:/x": b"x"})
bad_case("backslash", {"a\\b": b"x"})
bad_case("dots", {"a/./b": b"x"})
bad_case("empty_seg", {"a//b": b"x"})
p = os.path.join(out, "bad_symlink.zip")
with zipfile.ZipFile(p, "w") as z:
    i = zipfile.ZipInfo("CodePush/link"); i.external_attr = 0o120777 << 16; z.writestr(i, "/etc/passwd")
bad["symlink"] = True
p = os.path.join(out, "bad_dupe.zip")
with zipfile.ZipFile(p, "w") as z:
    z.writestr("a.txt", "1"); z.writestr("A.txt", "2")
bad["dupe"] = True
cases["_bad"] = sorted(bad)

# signing: fixed key pair, python-signed zip, tampered zip, wrong key
priv, pub = signing.generate_keypair()
open(os.path.join(out, "priv.pem"), "wb").write(priv)
open(os.path.join(out, "pub.pem"), "wb").write(pub)
priv_enc, pub_enc = signing.generate_keypair(passphrase="s3cret")
open(os.path.join(out, "priv_enc.pem"), "wb").write(priv_enc)
open(os.path.join(out, "pub_enc.pem"), "wb").write(pub_enc)
_, other_pub = signing.generate_keypair()
open(os.path.join(out, "other_pub.pem"), "wb").write(other_pub)
base = mk("unsigned.zip", {"CodePush/index.android.bundle": b"console.log(1)", "CodePush/assets/a.png": b"\x89PNG"})
h = signing.sign_zip(base, os.path.join(out, "signed.zip"), signing.load_private_key(priv))
sig_zip = zipfile.ZipFile(os.path.join(out, "signed.zip"))
files = {i.filename: sig_zip.read(i) for i in sig_zip.infolist()}
files["CodePush/index.android.bundle"] = b"evil()"
mk("tampered.zip", files)
cases["_signed"] = {"hash": h, "fingerprint": signing.fingerprint(signing.load_public_key(pub)),
                    "fingerprint_enc": signing.fingerprint(signing.load_public_key(pub_enc))}
json.dump(cases, open(os.path.join(out, "vectors.json"), "w"), indent=1, sort_keys=True)
print(json.dumps(cases, indent=1, sort_keys=True)[:700])
