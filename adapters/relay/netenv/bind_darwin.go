//go:build darwin

package netenv

import (
	"fmt"
	"strings"

	"golang.org/x/sys/unix"
)

func bindIfIndex(fd uintptr, network string, ifIndex int) error {
	if ifIndex <= 0 {
		return nil
	}
	if strings.Contains(network, "6") {
		if err := unix.SetsockoptInt(int(fd), unix.IPPROTO_IPV6, unix.IPV6_BOUND_IF, ifIndex); err != nil {
			return fmt.Errorf("IPV6_BOUND_IF(%d): %w", ifIndex, err)
		}
		return nil
	}
	if err := unix.SetsockoptInt(int(fd), unix.IPPROTO_IP, unix.IP_BOUND_IF, ifIndex); err != nil {
		return fmt.Errorf("IP_BOUND_IF(%d): %w", ifIndex, err)
	}
	return nil
}
