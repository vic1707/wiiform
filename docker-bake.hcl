# `docker buildx bake` builds the three command images from the Containerfile.
variable "REGISTRY" { default = "ghcr.io/vic1707" }
variable "TAG" { default = "dev" }
# The commit the images are built from, recorded in their labels and SOURCE.txt.
variable "WIIFORM_REVISION" { default = "unknown" }

group "default" { targets = ["wiiform", "wii-seed", "wii-nand"] }

target "wiiform" {
  dockerfile = "Containerfile"
  target     = "wiiform"
  tags       = ["${REGISTRY}/wiiform:${TAG}"]
  args       = { WIIFORM_REVISION = WIIFORM_REVISION }
}

target "wii-seed" {
  inherits = ["wiiform"]
  target   = "wii-seed"
  tags     = ["${REGISTRY}/wii-seed:${TAG}"]
}

target "wii-nand" {
  inherits = ["wiiform"]
  target   = "wii-nand"
  tags     = ["${REGISTRY}/wii-nand:${TAG}"]
}
