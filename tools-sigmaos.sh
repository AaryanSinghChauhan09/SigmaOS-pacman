#!/bin/bash
# tools-sigmaos.sh - Interconnect tool for SigmaOS component
# Provides integration with other SigmaOS components.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
COMPONENT_NAME="$(basename "$SCRIPT_DIR" | sed 's/SigmaOS-//')"

usage() {
    cat <<USAGE
Usage: tools-sigmaos.sh <command> [args]

Commands:
  info        Show component information
  status      Show component status
  peers       List peer components
  link        Link with peer components
  sync        Sync with peer components
  help        Show this help

Examples:
  tools-sigmaos.sh info
  tools-sigmaos.sh status
  tools-sigmaos.sh peers
USAGE
}

case "${1:-}" in
    info)
        echo "Component: SigmaOS-$COMPONENT_NAME"
        echo "Kind: component"
        echo "Version: 0.1.0"
        if [[ -f "$SCRIPT_DIR/COMPONENT.toml" ]]; then
            grep -E "^(kind|version|description)" "$SCRIPT_DIR/COMPONENT.toml" | head -5
        fi
        ;;
    status)
        echo "SigmaOS-$COMPONENT_NAME status:"
        echo "  Directory: $SCRIPT_DIR"
        echo "  Files:"
        ls -la "$SCRIPT_DIR" | grep -v "^total\|^d"
        ;;
    peers)
        echo "Peer components:"
        # List related components based on COMPONENT.toml
        if [[ -f "$SCRIPT_DIR/COMPONENT.toml" ]]; then
            grep -A 10 "\[contract\]" "$SCRIPT_DIR/COMPONENT.toml" | grep -E "provides|depends_on" || echo "  No dependencies declared"
        else
            echo "  No COMPONENT.toml found"
        fi
        ;;
    link)
        echo "Linking with peers..."
        # Check for peer components
        for peer in sigmaos-pm sigmaos-pkg-solver sigmaos-update-system; do
            if command -v "$peer" &>/dev/null || [[ -f "/usr/local/bin/$peer" ]]; then
                echo "  ✓ $peer found"
            else
                echo "  ✗ $peer not found"
            fi
        done
        ;;
    sync)
        echo "Syncing with peers..."
        # Component-specific sync logic can be added here
        echo "  No sync actions defined"
        ;;
    help|--help|-h)
        usage
        ;;
    *)
        usage
        exit 1
        ;;
esac
