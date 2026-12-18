#!/bin/sh
# Runs inside the pinned build image. Reads the guest binaries from /out (the
# sender and the payer's companion among them, the dynamic ones) and Cloak's
# cover list beside them, the pinned Pi package from /pi, the pinned Node.js
# runtime from /node, the reference wrapper from /wrapper and the companion's
# proving keys from /proof-setup, and writes /out/Image (the uncompressed
# kernel), /out/initrd.gz (the guest root) and /out/guest-manifest.txt (what
# went into both, with hashes).
#
# The root keeps everything under /usr (bin, sbin and lib are links into it),
# because the reference sandbox gives the agent the guest's /usr read-only and
# links its own /bin and /lib into it.
set -eu
kernel=$(ls /lib/modules)
root=$(mktemp -d)
chmod 0755 $root

image=/boot/vmlinuz-$kernel
case "$(dpkg --print-architecture)" in
arm64)
    arch=aarch64-linux-gnu
    node_arch=arm64
    node_dir=/node
    modules="vmw_vsock_virtio_transport virtio-rng virtio_blk dm-crypt xts aes-ce-cipher aes-ce-blk crc16 mbcache jbd2 crc32c_generic ext4"
    # Apple Virtualization.framework loads Debian's uncompressed arm64 Image.
    [ "$(dd if="$image" bs=1 skip=56 count=4 2>/dev/null)" = ARMd ]
    cp "$image" /out/Image
    ;;
amd64)
    arch=x86_64-linux-gnu
    node_arch=x64
    node_dir=/node-amd64
    modules="hv_sock hv_storvsc sd_mod dm-crypt xts aesni_intel crc32c_generic ext4"
    # LinuxKernelDirect loads the ELF inside the x86 boot image. The offsets
    # are the Linux/x86 boot protocol's setup_sects and payload fields.
    [ "$(dd if="$image" bs=1 skip=514 count=4 2>/dev/null)" = HdrS ]
    sectors=$(od -An -tu1 -j497 -N1 "$image")
    offset=$(od -An -tu4 -j584 -N4 "$image")
    length=$(od -An -tu4 -j588 -N4 "$image")
    # The bzImage payload ends in a four-byte uncompressed length.
    dd if="$image" iflag=skip_bytes,count_bytes skip="$(( (sectors+1)*512 + offset ))" count="$((length-4))" status=none > "$root/kernel.zst"
    zstd -qd "$root/kernel.zst" -o /out/Image -f
    rm "$root/kernel.zst"
    readelf -h /out/Image | grep -q 'Machine:.*X86-64'
    ;;
*) echo "unsupported guest architecture" >&2; exit 1 ;;
esac

mkdir -p $root/usr/bin $root/usr/sbin $root/usr/lib/$arch $root/usr/lib/modules $root/usr/lib/cloak \
	$root/usr/local/bin $root/usr/local/lib/node_modules/@earendil-works \
	$root/proc $root/sys $root/dev $root/tmp $root/newroot $root/run/cloak $root/home \
	$root/etc/cloak $root/etc/alternatives $root/etc/ld.so.conf.d $root/opt/cloak $root/var/lib/cloak-pay
ln -s usr/bin $root/bin
ln -s usr/sbin $root/sbin
ln -s usr/lib $root/lib

cp /bin/busybox $root/usr/bin/busybox
# kmod resolves dependencies for the target kernel, including drivers built
# into the kernel. Record the load order for early boot without copying kmod.
for module in $modules; do
    modprobe --set-version "$kernel" --show-depends "$module" >> "$root/module-deps"
done
awk '$1 == "insmod" && !seen[$2]++ {print $2}' "$root/module-deps" > "$root/module-files"
while IFS= read -r path; do
    name=$(basename "$path" .xz)
    xz -dc "$path" > "$root/usr/lib/modules/$name"
    echo "$name" >> "$root/usr/lib/cloak/modules"
done < "$root/module-files"
rm "$root/module-deps" "$root/module-files"
install -m 0755 /out/cloak-adapter /out/cloak-port /out/cloak-rewrite-check /out/cloak-daemon /out/cloak-agent-check \
	/out/cloak-runner /out/cloak-routing-probe /out/cloak-vsock-probe /out/cloak-sender /out/cloak-pay $root/usr/bin/
install -m 0444 /out/cover.json $root/etc/cloak/cover.json
install -m 0755 /src/init $root/init
install -m 0755 /src/boot $root/usr/lib/cloak/boot

# The payment disk: cryptsetup for LUKS2, e2fsprogs' mke2fs for ext4 (busybox's
# makes only ext2), and the program that opens or makes it. Its mount point is
# root's alone until the disk is mounted over it, the payer's home, so nothing
# the payer runs can keep its files anywhere but on the disk.
install -m 0755 /usr/sbin/cryptsetup /usr/sbin/mke2fs $root/usr/sbin/
install -m 0644 /etc/mke2fs.conf $root/etc/mke2fs.conf
install -m 0755 /src/pay-disk $root/usr/lib/cloak/pay-disk
chmod 0700 $root/var/lib/cloak-pay

# The payer's companion, which cloak-pay starts, and its four proving keys
# where the daemon looks for them, share/zkapi-clientd/proof-setup beside its
# bin/: root's, as everything in the root is, and read-only for every user.
# The agent's sandbox binds nothing of /opt but the wrapper.
mkdir -p $root/opt/zkapi/bin $root/opt/zkapi/share/zkapi-clientd/proof-setup
install -m 0755 /out/cloak-pay-walletd $root/opt/zkapi/bin/zkapi-walletd
install -m 0444 /proof-setup/request.pk /proof-setup/request.vk /proof-setup/withdrawal.pk /proof-setup/withdrawal.vk \
	$root/opt/zkapi/share/zkapi-clientd/proof-setup/

# The reference wrapper and what it runs: bash, bubblewrap, torsocks, the CA
# certificates it binds, Node.js and Pi, installed where `npm install -g` puts it,
# and curl for the agent's tools.
# The torsocks script's Debian-only block warns when libtorsocks is missing
# for another enabled architecture, using dpkg tools the guest does not carry;
# the guest has one architecture, so the block is left out. The package's own
# loader file puts libtorsocks on the library path, as LD_PRELOAD names it bare.
install -m 0755 /bin/bash /usr/bin/bwrap /usr/bin/curl $root/usr/bin/
sed '/^# -- Debian specific part$/,/^# -- Debian specific part ended$/d' /usr/bin/torsocks > $root/usr/bin/torsocks
chmod 0755 $root/usr/bin/torsocks
if grep -q dpkg $root/usr/bin/torsocks; then echo 'torsocks: Debian block still present' >&2; exit 1; fi
cp -a /usr/lib/$arch/torsocks $root/usr/lib/$arch/
cp /etc/ld.so.conf.d/torsocks-$arch.conf $root/etc/ld.so.conf.d/
cp -a /etc/ssl /etc/ca-certificates $root/etc/
mkdir -p $root/usr/share/ca-certificates
cp -a /usr/share/ca-certificates/. $root/usr/share/ca-certificates/
cp -a /wrapper $root/opt/cloak/wrapper
node=node-v26.15.1-linux-$node_arch
tar -xJf "$node_dir/$node.tar.xz" -C /tmp
install -m 0755 /tmp/$node/bin/node $root/usr/local/bin/node
mkdir -p $root/usr/local/share/doc/node
cp /tmp/$node/LICENSE $root/usr/local/share/doc/node/
pi=$root/usr/local/lib/node_modules/@earendil-works/pi-coding-agent
mkdir $pi
tar -xzf /pi/earendil-works-pi-coding-agent-1.10.0.tgz -C $pi --strip-components 1 --no-same-owner
ln -s ../lib/node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js $root/usr/local/bin/pi

# Everystate: statically-linked Linux TLA+ model checker & trace conformance
# verifier (MIT, zero JVM) + its formal-verification skill, available read-only on
# PATH inside Pi's bubblewrap sandbox for private offline protocol verification.
mkdir -p /tmp/everystate $root/usr/local/share/doc/everystate $root/usr/local/share/cloak/skills
tar -xzf /everystate/everystate-0.4.13.tgz -C /tmp/everystate --strip-components 1 --no-same-owner
install -m 0755 /tmp/everystate/native/linux-$node_arch/everystate $root/usr/local/bin/everystate
cp /tmp/everystate/LICENSE $root/usr/local/share/doc/everystate/LICENSE
cp -a /tmp/everystate/skills/formal-verification $root/usr/local/share/cloak/skills/formal-verification

# NVlabs/SoL-Pi: standalone zero-patch Pi efficiency extension (MIT),
# installed read-only under /usr/local/lib/node_modules/sol-pi. Driven solely
# by Cloak's read-only sol-pi.json (actionFusion + observationPack only).
if [ -d /sol-pi/src/sol-pi ]; then
	mkdir -p $root/usr/local/lib/node_modules/sol-pi/src $root/usr/local/share/doc/sol-pi
	cp -a /sol-pi/src/sol-pi $root/usr/local/lib/node_modules/sol-pi/src/sol-pi
	cp /sol-pi/package.json $root/usr/local/lib/node_modules/sol-pi/package.json
	cp /sol-pi/LICENSE $root/usr/local/share/doc/sol-pi/LICENSE
fi

# amd64 executables name /lib64/ld-linux-x86-64.so.2 as their interpreter.
if [ "$node_arch" = x64 ]; then
    mkdir -p "$root/usr/lib64"
    ln -s usr/lib64 "$root/lib64"
fi

# Shared libraries the dynamic programs need, from this image's glibc.
for elf in /bin/bash /usr/bin/bwrap /usr/bin/curl $root/usr/local/bin/node /usr/lib/$arch/torsocks/libtorsocks.so $root/usr/bin/cloak-sender \
	/usr/sbin/cryptsetup /usr/sbin/mke2fs $root/opt/zkapi/bin/zkapi-walletd; do
	ldd $elf | awk '/=>/ { print $3 } /ld-linux/ { print $1 }'
done | sort -u | while read -r library; do
	case $library in
	/lib64/ld-linux-*) cp -L "$library" "$root/usr/lib64/" ;;
	/lib/ld-linux-*|/usr/lib/ld-linux-*) cp -L $library $root/usr/lib/ ;;
	*) cp -L $library $root/usr/lib/$arch/ ;;
	esac
done
echo /usr/lib/$arch > $root/etc/ld.so.conf.d/$arch.conf
echo 'include /etc/ld.so.conf.d/*.conf' > $root/etc/ld.so.conf
ldconfig -r $root

cat > $root/etc/passwd <<PASSWD
root:x:0:0:root:/:/bin/sh
adapter:x:1001:1001:adapter:/:/bin/sh
checker:x:1002:1002:checker:/:/bin/sh
zkapi:x:1004:1004:zkapi:/:/bin/sh
agent:x:1005:1005:agent:/home/agent:/bin/sh
torport:x:1006:1006:torport:/:/bin/sh
sender:x:1007:1007:sender:/:/bin/sh
door:x:1008:1008:door:/:/bin/sh
pay:x:1009:1009:pay:/var/lib/cloak-pay:/bin/sh
PASSWD
cat > $root/etc/group <<GROUP
root:x:0:
adapter:x:1001:
checker:x:1002:
rewriter:x:1003:adapter,checker,zkapi
zkapi:x:1004:
agent:x:1005:
torport:x:1006:
sender:x:1007:
door:x:1008:
pay:x:1009:
GROUP
chmod 0755 $root/run/cloak
chmod 1777 $root/tmp

(cd $root && find . | LC_ALL=C sort | cpio -o -H newc -R 0:0 --reproducible --quiet) | gzip -n -9 > /out/initrd.gz

{
	dpkg-query -W linux-image-$kernel busybox-static bash bubblewrap torsocks ca-certificates libc6 libstdc++6 libatomic1 libgcc-s1 libcap2 libselinux1 libpcre2-8-0 libtinfo6
	# curl and the libraries only it loads: 21.2 MB of the root, 8.4 MB of initrd.gz (14 November 2026).
	dpkg-query -W curl libcurl4t64 libssl3t64 libgnutls30t64 libunistring5 libp11-kit0 libkrb5-3 libzstd1 libgmp10 \
		libgssapi-krb5-2 libldap2 libssh2-1t64 libhogweed6t64 libnettle8t64 libnghttp3-9 libnghttp2-14 libk5crypto3 \
		libidn2-0 libbrotli1 librtmp1 libsasl2-2 libtasn1-6 libpsl5t64 zlib1g libffi8 libkrb5support0 libcom-err2 libkeyutils1
	# The payment disk's tools and the libraries only they load.
	dpkg-query -W cryptsetup-bin libcryptsetup12 libdevmapper1.02.1 libjson-c5 libpopt0 libuuid1 libblkid1 libudev1 \
		e2fsprogs libext2fs2t64
	(cd "$node_dir" && sha256sum "$node.tar.xz")
	(cd /pi && sha256sum earendil-works-pi-coding-agent-1.10.0.tgz)
	(cd /everystate && sha256sum everystate-0.4.13.tgz)
	(cd $root/usr/local/bin && sha256sum everystate)
	(cd /proof-setup && sha256sum request.pk request.vk withdrawal.pk withdrawal.vk)
	cd /out && sha256sum Image initrd.gz cloak-adapter cloak-port cloak-rewrite-check cloak-daemon cloak-agent-check \
		cloak-runner cloak-routing-probe cloak-vsock-probe cloak-sender cloak-pay cloak-pay-walletd cover.json
} > /out/guest-manifest.txt
cat /out/guest-manifest.txt
