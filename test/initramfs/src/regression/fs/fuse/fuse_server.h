/* SPDX-License-Identifier: MPL-2.0 */

#ifndef FUSE_SERVER_H
#define FUSE_SERVER_H

#include <fcntl.h>
#include <linux/fuse.h>
#include <stdint.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#include "../../common/test.h"

#define MOUNT_DIR "/tmp/fuse_mount"
#define MAX_NODES 16
#define MAX_NAME_LEN 31
#define MAX_FILE_SIZE (64 * 1024)
#define MAX_REQUEST_SIZE (MAX_FILE_SIZE + 4096)

struct node {
	uint64_t parent;
	char name[MAX_NAME_LEN + 1];
	uint32_t mode;
	size_t size;
	char data[MAX_FILE_SIZE];
};

static struct node nodes[MAX_NODES] = {
	[FUSE_ROOT_ID] = { .parent = FUSE_ROOT_ID, .mode = S_IFDIR | 0755 },
};
static int dev_fd;
static pid_t server_pid;

static int mount_fuse(int fd, const char *dir)
{
	char options[64];

	snprintf(options, sizeof(options),
		 "fd=%d,rootmode=40000,user_id=0,group_id=0", fd);
	return mount("fuse", dir, "fuse", 0, options);
}

static void reply(struct fuse_in_header *in, int error, const void *arg,
		  size_t arg_len)
{
	static struct {
		struct fuse_out_header header;
		char arg[MAX_FILE_SIZE];
	} out;

	out.header.len = sizeof(out.header) + arg_len;
	out.header.error = error;
	out.header.unique = in->unique;
	memcpy(out.arg, arg, arg_len);
	CHECK(write(dev_fd, &out, out.header.len));
}

static void reply_error(struct fuse_in_header *in, int error)
{
	reply(in, -error, "", 0);
}

static void fill_attr(struct fuse_attr *attr, uint64_t ino)
{
	attr->ino = ino;
	attr->mode = nodes[ino].mode;
	attr->nlink = S_ISDIR(nodes[ino].mode) ? 2 : 1;
	attr->size = nodes[ino].size;
}

static void reply_attr(struct fuse_in_header *in, uint64_t ino)
{
	struct fuse_attr_out out = {};

	fill_attr(&out.attr, ino);
	reply(in, 0, &out, sizeof(out));
}

static uint64_t find_node(uint64_t parent, const char *name)
{
	for (uint64_t ino = FUSE_ROOT_ID + 1; ino < MAX_NODES; ino++)
		if (nodes[ino].parent == parent &&
		    strcmp(nodes[ino].name, name) == 0)
			return ino;
	return 0;
}

static int is_empty_dir(uint64_t ino)
{
	for (uint64_t child = FUSE_ROOT_ID + 1; child < MAX_NODES; child++)
		if (nodes[child].parent == ino)
			return 0;
	return 1;
}

static void create_node(struct fuse_in_header *in, const char *name,
			uint32_t mode, const char *data)
{
	struct fuse_entry_out out = {};
	uint64_t ino = FUSE_ROOT_ID + 1;

	while (ino < MAX_NODES && nodes[ino].parent != 0)
		ino++;
	if (ino == MAX_NODES || strlen(name) > MAX_NAME_LEN) {
		reply_error(in, ENOSPC);
		return;
	}

	nodes[ino].parent = in->nodeid;
	nodes[ino].mode = mode;
	nodes[ino].size = strlen(data);
	strcpy(nodes[ino].name, name);
	strcpy(nodes[ino].data, data);

	out.nodeid = ino;
	fill_attr(&out.attr, ino);
	reply(in, 0, &out, sizeof(out));
}

static void remove_node(struct fuse_in_header *in, const char *name)
{
	uint64_t ino = find_node(in->nodeid, name);

	if (ino == 0) {
		reply_error(in, ENOENT);
	} else if (!is_empty_dir(ino)) {
		reply_error(in, ENOTEMPTY);
	} else {
		memset(&nodes[ino], 0, sizeof(nodes[ino]));
		reply_error(in, 0);
	}
}

static void rename_node(struct fuse_in_header *in, uint64_t new_parent,
			const char *old_name)
{
	const char *new_name = old_name + strlen(old_name) + 1;
	uint64_t ino = find_node(in->nodeid, old_name);
	uint64_t replaced = find_node(new_parent, new_name);

	if (ino == 0) {
		reply_error(in, ENOENT);
		return;
	}

	if (replaced != 0)
		memset(&nodes[replaced], 0, sizeof(nodes[replaced]));
	nodes[ino].parent = new_parent;
	strcpy(nodes[ino].name, new_name);
	reply_error(in, 0);
}

static void set_attr(struct fuse_in_header *in, struct fuse_setattr_in *arg)
{
	struct node *node = &nodes[in->nodeid];

	if (arg->valid & FATTR_SIZE) {
		if (arg->size > MAX_FILE_SIZE) {
			reply_error(in, EFBIG);
			return;
		}
		if (arg->size > node->size)
			memset(node->data + node->size, 0,
			       arg->size - node->size);
		node->size = arg->size;
	}
	if (arg->valid & FATTR_MODE)
		node->mode = (node->mode & S_IFMT) | (arg->mode & ~S_IFMT);

	reply_attr(in, in->nodeid);
}

static void read_node(struct fuse_in_header *in, struct fuse_read_in *arg)
{
	struct node *node = &nodes[in->nodeid];
	size_t len = 0;

	if (arg->offset < node->size) {
		len = node->size - arg->offset;
		if (len > arg->size)
			len = arg->size;
	}
	reply(in, 0, node->data + arg->offset, len);
}

static void write_node(struct fuse_in_header *in, struct fuse_write_in *arg)
{
	struct node *node = &nodes[in->nodeid];
	struct fuse_write_out out = { .size = arg->size };

	if (arg->offset + arg->size > MAX_FILE_SIZE) {
		reply_error(in, EFBIG);
		return;
	}

	memcpy(node->data + arg->offset, arg + 1, arg->size);
	if (node->size < arg->offset + arg->size)
		node->size = arg->offset + arg->size;
	reply(in, 0, &out, sizeof(out));
}

static void read_dir(struct fuse_in_header *in, struct fuse_read_in *arg)
{
	char buf[MAX_NODES * FUSE_DIRENT_ALIGN(FUSE_NAME_OFFSET + MAX_NAME_LEN)];
	size_t len = 0;

	for (uint64_t ino = arg->offset + 1; ino < MAX_NODES; ino++) {
		struct fuse_dirent *dirent = (void *)(buf + len);
		size_t name_len = strlen(nodes[ino].name);

		if (ino == FUSE_ROOT_ID || nodes[ino].parent != in->nodeid)
			continue;
		if (len + FUSE_DIRENT_ALIGN(FUSE_NAME_OFFSET + name_len) >
		    arg->size)
			break;

		memset(dirent, 0,
		       FUSE_DIRENT_ALIGN(FUSE_NAME_OFFSET + name_len));
		dirent->ino = ino;
		dirent->off = ino;
		dirent->namelen = name_len;
		dirent->type = nodes[ino].mode >> 12;
		memcpy(dirent->name, nodes[ino].name, name_len);
		len += FUSE_DIRENT_ALIGN(FUSE_NAME_OFFSET + name_len);
	}
	reply(in, 0, buf, len);
}

static void serve(void)
{
	static char buf[MAX_REQUEST_SIZE];
	struct fuse_in_header *in = (void *)buf;
	void *arg = in + 1;

	for (;;) {
		if (read(dev_fd, buf, sizeof(buf)) < 0)
			_exit(errno == ENODEV ? EXIT_SUCCESS : EXIT_FAILURE);

		switch (in->opcode) {
		case FUSE_INIT: {
			struct fuse_init_out out = {
				.major = FUSE_KERNEL_VERSION,
				.minor = FUSE_KERNEL_MINOR_VERSION,
				.max_write = MAX_FILE_SIZE,
			};

			reply(in, 0, &out, sizeof(out));
			break;
		}
		case FUSE_LOOKUP: {
			struct fuse_entry_out out = {};

			out.nodeid = find_node(in->nodeid, arg);
			if (out.nodeid == 0) {
				reply_error(in, ENOENT);
				break;
			}
			fill_attr(&out.attr, out.nodeid);
			reply(in, 0, &out, sizeof(out));
			break;
		}
		case FUSE_GETATTR:
			reply_attr(in, in->nodeid);
			break;
		case FUSE_SETATTR:
			set_attr(in, arg);
			break;
		case FUSE_MKNOD: {
			struct fuse_mknod_in *mknod = arg;

			create_node(in, (char *)(mknod + 1), mknod->mode, "");
			break;
		}
		case FUSE_MKDIR: {
			struct fuse_mkdir_in *mkdir = arg;

			create_node(in, (char *)(mkdir + 1),
				    S_IFDIR | mkdir->mode, "");
			break;
		}
		case FUSE_SYMLINK:
			create_node(in, arg, S_IFLNK | 0777,
				    (char *)arg + strlen(arg) + 1);
			break;
		case FUSE_READLINK:
			reply(in, 0, nodes[in->nodeid].data,
			      nodes[in->nodeid].size);
			break;
		case FUSE_UNLINK:
		case FUSE_RMDIR:
			remove_node(in, arg);
			break;
		case FUSE_RENAME: {
			struct fuse_rename_in *rename = arg;

			rename_node(in, rename->newdir, (char *)(rename + 1));
			break;
		}
		case FUSE_OPEN:
		case FUSE_OPENDIR: {
			struct fuse_open_out out = {};

			if (strncmp(nodes[in->nodeid].name, "direct", 6) == 0)
				out.open_flags = FOPEN_DIRECT_IO;
			reply(in, 0, &out, sizeof(out));
			break;
		}
		case FUSE_READ:
			read_node(in, arg);
			break;
		case FUSE_WRITE:
			write_node(in, arg);
			break;
		case FUSE_READDIR:
			read_dir(in, arg);
			break;
		case FUSE_STATFS: {
			struct fuse_statfs_out out = {
				.st.blocks = MAX_NODES,
				.st.bsize = MAX_FILE_SIZE,
				.st.namelen = MAX_NAME_LEN,
			};

			reply(in, 0, &out, sizeof(out));
			break;
		}
		case FUSE_FLUSH:
		case FUSE_FSYNC:
		case FUSE_FSYNCDIR:
		case FUSE_RELEASE:
		case FUSE_RELEASEDIR:
			reply_error(in, 0);
			break;
		case FUSE_FORGET:
		case FUSE_BATCH_FORGET:
		case FUSE_INTERRUPT:
			break;
		default:
			reply_error(in, ENOSYS);
			break;
		}
	}
}

static void start_fuse(void)
{
	CHECK(mkdir(MOUNT_DIR, 0755));
	dev_fd = CHECK(open("/dev/fuse", O_RDWR));
	CHECK(mount_fuse(dev_fd, MOUNT_DIR));

	server_pid = CHECK(fork());
	if (server_pid == 0)
		serve();
}

static int stop_fuse(void)
{
	int status;

	if (umount(MOUNT_DIR) < 0 || waitpid(server_pid, &status, 0) < 0 ||
	    close(dev_fd) < 0 || rmdir(MOUNT_DIR) < 0)
		return -1;
	if (!WIFEXITED(status) || WEXITSTATUS(status) != EXIT_SUCCESS) {
		errno = ECHILD;
		return -1;
	}
	return 0;
}

#endif
