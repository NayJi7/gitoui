# Homebrew formula for gitoui, served from the NayJi7/homebrew-tap repository:
#
#   brew install nayji7/tap/gitoui
#
# Installs the prebuilt release binaries (Linux uses the static musl builds).
# On every release, bump the version in the four URLs and the four sha256
# values from the release's checksum.txt.
class Gitoui < Formula
  desc "Terminal Git client with an image-rendered commit graph and GitHub PRs"
  homepage "https://gitoui.nayji7.xyz/"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.7/gitoui-0.5.7-aarch64-apple-darwin.tar.gz"
      sha256 "d721b66b243b4ca9d228298511082dfb0b349b51885c32eb0a6e75659abd0293"
    end
    on_intel do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.7/gitoui-0.5.7-x86_64-apple-darwin.tar.gz"
      sha256 "8dacbd0db48898f6224760fc9dcc51718474d5cda436fffe507a302f068a200b"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.7/gitoui-0.5.7-aarch64-unknown-linux-musl.tar.gz"
      sha256 "2c3bdf969352e4338a3e87ae1b44942341bdb075b3dcc1139a6805f4168ae804"
    end
    on_intel do
      url "https://github.com/NayJi7/gitoui/releases/download/v0.5.7/gitoui-0.5.7-x86_64-unknown-linux-musl.tar.gz"
      sha256 "078306e426640e8e21006d5cbec90f2309078dfc572a246d82cc9765fba5b386"
    end
  end

  def install
    bin.install "gitoui"
  end

  test do
    assert_match "gitoui #{version}", shell_output("#{bin}/gitoui --version")
  end
end
