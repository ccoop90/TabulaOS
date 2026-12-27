#include "boot-animation.h"

#include <drm/drm.h>
#include <drm/drm_mode.h>
#include <errno.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>

enum { COLUMNS = 27, ROWS = 11, LETTERS = 6, FIRST_COLUMN = 2, FIRST_ROW = 4 };

/* Sizes are in the design's own pixels; the board is 706 of them wide. */
#define DESIGN_WIDTH 814.0
#define CELL 22
#define GAP 4
#define CORNER 4
#define GLOW 10
#define GLOW_STRENGTH 0.45

#define SPEED 1.2
#define FALL_SPEED (24 * SPEED)    /* rows a second */
#define FLASH_SECONDS (0.225 / SPEED)
#define SHIMMER_SPEED (28 * SPEED) /* columns a second */
#define SHIMMER_REACH 2.2
#define SHIMMER_SECONDS (1.15 / SPEED)
#define CLEAR_SECONDS (0.45 / SPEED)

enum color {
    BACKGROUND = 0x0f1318,
    PANEL = 0x161b22,
    EMPTY_CELL = 0x1c222b,
    LINE = 0x252d38,
    AMBER = 0xf59e0b,
    FALLING = 0xfbbf24,
    FLASH = 0xfde68a,
    LABEL = 0x64748b,
};

/* Five rows of three columns for each letter, left column in the high bit. */
static const unsigned char word[LETTERS][5] = {
    {7, 2, 2, 2, 2}, {2, 5, 7, 5, 5}, {6, 5, 6, 5, 6},
    {5, 5, 5, 5, 7}, {4, 4, 4, 4, 7}, {2, 5, 7, 5, 5},
};

struct piece {
    int count;
    struct {
        int column, row;
    } cells[4];
    double starts, lands;
};

static struct piece pieces[LETTERS * 5];
static int piece_count;

extern const unsigned char boot_label[] __attribute__((visibility("hidden")));
__asm__(".pushsection .rodata\n"
        ".hidden boot_label\n"
        ".global boot_label\n"
        "boot_label: .incbin \"boot-label.pgm\"\n"
        ".popsection\n");

static int request(int display, unsigned long kind, void *details) {
    int result;
    do {
        result = ioctl(display, kind, details);
    } while (result != 0 && (errno == EINTR || errno == EAGAIN));
    return result;
}

uint32_t *framebuffer_map(int display, uint32_t handle, size_t size) {
    struct drm_mode_map_dumb map = {.handle = handle};
    if (request(display, DRM_IOCTL_MODE_MAP_DUMB, &map) != 0) {
        return NULL;
    }
    void *pixels = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, display,
                        (off_t)map.offset);
    return pixels == MAP_FAILED ? NULL : pixels;
}

bool framebuffer_create(int display, int width, int height,
                        struct framebuffer *framebuffer) {
    struct drm_mode_create_dumb create = {.width = width, .height = height, .bpp = 32};
    *framebuffer = (struct framebuffer){0};
    if (request(display, DRM_IOCTL_MODE_CREATE_DUMB, &create) != 0) {
        return false;
    }
    framebuffer->handle = create.handle;
    framebuffer->stride = create.pitch / sizeof(uint32_t);
    framebuffer->size = create.size;
    struct drm_mode_fb_cmd add = {.width = width, .height = height,
                                  .pitch = create.pitch, .bpp = 32, .depth = 24,
                                  .handle = create.handle};
    framebuffer->pixels = framebuffer_map(display, create.handle, create.size);
    if (framebuffer->pixels == NULL
        || request(display, DRM_IOCTL_MODE_ADDFB, &add) != 0) {
        framebuffer_free(display, framebuffer);
        return false;
    }
    framebuffer->id = add.fb_id;
    return true;
}

void framebuffer_free(int display, struct framebuffer *framebuffer) {
    struct drm_mode_destroy_dumb destroy = {.handle = framebuffer->handle};
    if (framebuffer->id != 0) {
        request(display, DRM_IOCTL_MODE_RMFB, &framebuffer->id);
    }
    if (framebuffer->pixels != NULL) {
        munmap(framebuffer->pixels, framebuffer->size);
    }
    if (framebuffer->handle != 0) {
        request(display, DRM_IOCTL_MODE_DESTROY_DUMB, &destroy);
    }
    *framebuffer = (struct framebuffer){0};
}

int framebuffer_send(int display, uint32_t id, struct area area) {
    struct drm_clip_rect clip = {area.left, area.top, area.right, area.bottom};
    struct drm_mode_fb_dirty_cmd dirty = {
        .fb_id = id, .num_clips = 1, .clips_ptr = (uintptr_t)&clip};
    return request(display, DRM_IOCTL_MODE_DIRTYFB, &dirty);
}

/* Splits each letter into blocks of up to four cells, from the bottom up. */
static void build_pieces(void) {
    static const int steps[][2] = {{0, 1}, {0, -1}, {-1, 0}, {1, 0}};
    double time = 0;
    for (int letter = 0; letter < LETTERS; letter++) {
        bool left[5][3];
        int remaining = 0;
        for (int row = 0; row < 5; row++) {
            for (int column = 0; column < 3; column++) {
                left[row][column] = word[letter][row] & (4 >> column);
                remaining += left[row][column];
            }
        }
        while (remaining > 0) {
            struct piece *piece = &pieces[piece_count++];
            int top = 4;
            while (piece->count < 4) {
                int best_row = -1, best_column = 0;
                for (int cell = 0; cell < (piece->count ? piece->count : 15); cell++) {
                    for (int step = 0; step < (piece->count ? 4 : 1); step++) {
                        int row = cell / 3, column = cell % 3;
                        if (piece->count > 0) {
                            row = piece->cells[cell].row + steps[step][0];
                            column = piece->cells[cell].column + steps[step][1];
                        }
                        if (row >= 0 && row < 5 && column >= 0 && column < 3
                            && left[row][column] && row > best_row) {
                            best_row = row;
                            best_column = column;
                        }
                    }
                }
                if (best_row < 0) {
                    break;
                }
                left[best_row][best_column] = false;
                remaining--;
                top = best_row < top ? best_row : top;
                piece->cells[piece->count].row = best_row;
                piece->cells[piece->count++].column = best_column;
            }
            for (int cell = 0; cell < piece->count; cell++) {
                piece->cells[cell].row += FIRST_ROW;
                piece->cells[cell].column += FIRST_COLUMN + letter * 4;
            }
            piece->starts = time;
            time += (FIRST_ROW + top + 2) / FALL_SPEED;
            piece->lands = time;
        }
    }
}

double animation_length(void) {
    if (piece_count == 0) {
        build_pieces();
    }
    return pieces[piece_count - 1].lands + SHIMMER_SECONDS + CLEAR_SECONDS;
}

static uint32_t mix(uint32_t below, uint32_t color, double amount) {
    int weight = (int)(amount * 65536), result = 0;
    for (int shift = 0; shift <= 16; shift += 8) {
        int from = below >> shift & 0xff, to = color >> shift & 0xff;
        result |= (from + (((to - from) * weight + 32768) >> 16)) << shift;
    }
    return result;
}

/* How much of a pixel lies inside a rounded rectangle, by its distance. */
static double inside(double x, double y, double width, double height, double corner) {
    double across = fabs(x - width / 2) - width / 2 + corner;
    double down = fabs(y - height / 2) - height / 2 + corner;
    double distance = hypot(fmax(across, 0), fmax(down, 0))
                      + fmin(fmax(across, down), 0) - corner;
    return fmin(fmax(0.5 - distance, 0), 1);
}

struct canvas {
    uint32_t *pixels;
    int stride, width, height;
};

static void rounded(struct canvas canvas, double left, double top, double width,
                    double height, double corner, uint32_t color) {
    for (int y = (int)top - 1; y <= top + height; y++) {
        for (int x = (int)left - 1; x <= left + width; x++) {
            if (x >= 0 && y >= 0 && x < canvas.width && y < canvas.height) {
                uint32_t *pixel = &canvas.pixels[(size_t)y * canvas.stride + x];
                *pixel = mix(*pixel, color, inside(x + 0.5 - left, y + 0.5 - top,
                                                   width, height, corner));
            }
        }
    }
}

/* One side of a blurred edge pair: how strong the blur is at this position. */
static double blurred(double position, double length, double spread) {
    double reach = spread * sqrt(2);
    return (erf(position / reach) - erf((position - length) / reach)) / 2;
}

static void draw_label(struct canvas canvas, int center, int top) {
    int width, height, start;
    if (sscanf((const char *)boot_label, "P5 %d %d 255%n", &width, &height, &start) != 2) {
        return;
    }
    const unsigned char *shade = boot_label + start + 1;
    for (int y = 0; y < height; y++) {
        for (int x = 0; x < width; x++) {
            uint32_t *pixel = &canvas.pixels[(size_t)(top + y) * canvas.stride
                                             + center - width / 2 + x];
            *pixel = mix(*pixel, LABEL, shade[y * width + x] / 255.0);
        }
    }
}

bool animation_start(struct animation *animation, uint32_t *screen, int stride,
                     int width, int height) {
    double scale = width / DESIGN_WIDTH;
    int cell = (int)lround(CELL * scale), gap = (int)lround(GAP * scale);
    int pitch = cell + gap, board_width = COLUMNS * pitch + gap;
    int board_height = ROWS * pitch + gap, padding = (int)lround(28 * scale);
    double line = fmax(scale, 1);
    size_t size = (size_t)board_width * board_height * sizeof(uint32_t);
    animation_length();
    *animation = (struct animation){
        .screen = screen, .stride = stride, .scale = scale, .cell = cell,
        .gap = gap, .pitch = pitch, .width = board_width, .height = board_height,
        .left = (width - board_width) / 2, .top = (height - board_height) / 2 + padding / 2,
        .empty = malloc(size), .shown = malloc(size), .next = malloc(size),
        .block = malloc((size_t)(cell + 2) * (cell + 2)),
    };
    if (!animation->empty || !animation->shown || !animation->next || !animation->block) {
        animation_end(animation);
        return false;
    }
    /* A copy in normal memory, because reading the display's own is very slow. */
    uint32_t *still = malloc((size_t)width * height * sizeof(uint32_t));
    if (still == NULL) {
        animation_end(animation);
        return false;
    }
    struct canvas canvas = {still, width, width, height};
    int label = (int)lround(34 * width / 1440.0), space = (int)lround(18 * scale);
    double card_left = animation->left - padding - line;
    double card_top = animation->top - space - label - padding - line;
    double card_width = board_width + 2 * (padding + line);
    double card_height = animation->top + board_height + padding + line - card_top;
    double across[width];
    for (int x = 0; x < width; x++) {
        across[x] = blurred(x + 0.5 - card_left, card_width, 25 * scale);
    }
    for (int y = 0; y < height; y++) {
        double down = blurred(y + 0.5 - card_top - 20 * scale, card_height, 25 * scale);
        for (int x = 0; x < width; x++) {
            still[(size_t)y * width + x] = mix(BACKGROUND, 0, 0.5 * down * across[x]);
        }
    }
    rounded(canvas, card_left, card_top, card_width, card_height, 16 * scale, LINE);
    rounded(canvas, card_left + line, card_top + line, card_width - 2 * line,
            card_height - 2 * line, 16 * scale - line, PANEL);
    if (width == 1440) {
        draw_label(canvas, width / 2, animation->top - space - label);
    }
    rounded(canvas, animation->left, animation->top, board_width, board_height,
            8 * scale, BACKGROUND);
    for (int row = 0; row < ROWS; row++) {
        for (int column = 0; column < COLUMNS; column++) {
            double x = animation->left + gap + column * pitch;
            double y = animation->top + gap + row * pitch;
            rounded(canvas, x - line / 2, y - line / 2, cell + line, cell + line,
                    CORNER * scale + line / 2, LINE);
            rounded(canvas, x + line / 2, y + line / 2, cell - line, cell - line,
                    CORNER * scale - line / 2, EMPTY_CELL);
        }
    }
    for (int y = 0; y < height; y++) {
        memcpy(screen + (size_t)y * stride, still + (size_t)y * width,
               width * sizeof(uint32_t));
    }
    for (int y = 0; y < board_height; y++) {
        memcpy(animation->empty + (size_t)y * board_width,
               still + (size_t)(animation->top + y) * width + animation->left,
               board_width * sizeof(uint32_t));
    }
    memcpy(animation->shown, animation->empty, size);
    free(still);
    for (int y = 0; y < cell + 2; y++) {
        for (int x = 0; x < cell + 2; x++) {
            animation->block[y * (cell + 2) + x] = (unsigned char)lround(
                255 * inside(x - 0.5, y - 0.5, cell, cell, CORNER * scale));
        }
    }
    return true;
}

static void draw_glow(struct animation *animation, int column, int row, double boost,
                      double opacity) {
    double spread = (GLOW + boost * GLOW) / 2 * animation->scale;
    int reach = (int)(3 * spread), size = animation->cell + 2 * reach;
    int left = animation->gap + column * animation->pitch - reach;
    int top = animation->gap + row * animation->pitch - reach;
    double strength[size];
    for (int index = 0; index < size; index++) {
        strength[index] = blurred(index + 0.5 - reach, animation->cell, spread);
    }
    for (int y = top < 0 ? -top : 0; y < size && top + y < animation->height; y++) {
        uint32_t *line = animation->next + (size_t)(top + y) * animation->width;
        for (int x = left < 0 ? -left : 0; x < size && left + x < animation->width; x++) {
            line[left + x] = mix(line[left + x], AMBER,
                                 opacity * GLOW_STRENGTH * strength[x] * strength[y]);
        }
    }
}

static void draw_block(struct animation *animation, int column, double row,
                       uint32_t color, double opacity) {
    int size = animation->cell + 2;
    int left = animation->gap + column * animation->pitch - 1;
    int top = animation->gap + (int)lround(row * animation->pitch) - 1;
    for (int y = top < 0 ? -top : 0; y < size && top + y < animation->height; y++) {
        uint32_t *line = animation->next + (size_t)(top + y) * animation->width + left;
        for (int x = 0; x < size; x++) {
            line[x] = mix(line[x], color, opacity * animation->block[y * size + x] / 255);
        }
    }
}

/* Copies what differs from the last picture to the screen. */
static bool show_changes(struct animation *animation, struct area *changed) {
    int width = animation->width;
    *changed = (struct area){width, animation->height, 0, 0};
    for (int y = 0; y < animation->height; y++) {
        uint32_t *before = animation->shown + (size_t)y * width;
        uint32_t *after = animation->next + (size_t)y * width;
        if (memcmp(before, after, width * sizeof(uint32_t)) == 0) {
            continue;
        }
        int first = 0, last = width - 1;
        while (before[first] == after[first]) {
            first++;
        }
        while (before[last] == after[last]) {
            last--;
        }
        memcpy(animation->screen + (size_t)(animation->top + y) * animation->stride
                   + animation->left + first,
               after + first, (last - first + 1) * sizeof(uint32_t));
        changed->left = first < changed->left ? first : changed->left;
        changed->right = last + 1 > changed->right ? last + 1 : changed->right;
        changed->top = y < changed->top ? y : changed->top;
        changed->bottom = y + 1;
    }
    uint32_t *shown = animation->next;
    animation->next = animation->shown;
    animation->shown = shown;
    if (changed->bottom == 0) {
        return false;
    }
    changed->left += animation->left;
    changed->right += animation->left;
    changed->top += animation->top;
    changed->bottom += animation->top;
    return true;
}

bool animation_draw(struct animation *animation, double seconds, double fade,
                    struct area *changed) {
    double moment = fmod(seconds, animation_length());
    double complete = pieces[piece_count - 1].lands;
    double shimmer = moment < complete ? -100 : -3 + SHIMMER_SPEED * (moment - complete);
    double opacity = 1 - fade;
    if (moment > complete + SHIMMER_SECONDS) {
        opacity *= 1 - (moment - complete - SHIMMER_SECONDS) / CLEAR_SECONDS;
        shimmer = -100;
    }
    memcpy(animation->next, animation->empty,
           (size_t)animation->width * animation->height * sizeof(uint32_t));
    for (int pass = 0; pass < 2; pass++) {
        for (int index = 0; index < piece_count && pieces[index].starts <= moment; index++) {
            const struct piece *piece = &pieces[index];
            bool landed = moment >= piece->lands;
            double above = landed ? 0 : (piece->lands - moment) * FALL_SPEED;
            for (int cell = 0; cell < piece->count; cell++) {
                int column = piece->cells[cell].column, row = piece->cells[cell].row;
                double boost = fmax(0, 1 - fabs(column - shimmer) / SHIMMER_REACH);
                if (pass == 0 && landed) {
                    draw_glow(animation, column, row, boost, opacity);
                } else if (pass == 1 && row - above >= -1) {
                    bool bright = landed && (moment - piece->lands < FLASH_SECONDS || boost > 0.25);
                    draw_block(animation, column, row - above,
                               bright ? FLASH : landed ? AMBER : FALLING, opacity);
                }
            }
        }
    }
    return show_changes(animation, changed);
}

void animation_end(struct animation *animation) {
    free(animation->empty);
    free(animation->shown);
    free(animation->next);
    free(animation->block);
    *animation = (struct animation){0};
}
