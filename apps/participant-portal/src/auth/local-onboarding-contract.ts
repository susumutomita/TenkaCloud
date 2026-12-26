/** Fresh-clone local hosting builds the screens with Bun and the host with Rust; Docker is needed for Docker exercises. */
export const LOCAL_ONBOARDING_COMMANDS = [
  "git clone https://github.com/susumutomita/TenkaCloud.git",
  "cd TenkaCloud",
  "make install",
  "make local",
] as const;
